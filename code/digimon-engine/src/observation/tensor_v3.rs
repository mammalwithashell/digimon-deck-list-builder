//! Native single-pass `standard_v3` observation tensor builder (`5,570` floats).
//!
//! Strictly read-only projection of `&Game` that writes `standard_v3` directly
//! in one allocation (no `v2` intermediate build/copy), surfacing:
//! - Active combat context + direct `is_current_attacker` / `is_current_defender`
//!   flags on permanent entities,
//! - 12 player-level floodgate / restriction modifiers per player,
//! - `delay_armed`, `placed_this_turn`, `turn_played_delta`, `summoning_sick`,
//!   `effective_dp`, `dp_modifier_delta`, `effective_sa_delta`, `effective_level`,
//!   `is_digimon_now`, `cannot_be_blocked`, `facedown_source_count`, 2 visible
//!   `linked_card_id`s, and 16 active permanent modifier/keyword bits,
//! - Strict permutation equivariance (no `slot / 14.0` index leak),
//! - Fair-information remaining unseen / hand / trash decklist counts.

use crate::action::space::{
    ACTION_SPACE_SIZE, ATTACK_START, BREEDING_TARGET, DIGIVOLVE_START, DNA_DIGIVOLVE_START,
    EFFECTS_PER_PERMANENT, FIELDS_PER_HAND, FIELD_EFFECT_SLOT_FOR_LINK, FIELD_EFFECT_SLOT_FOR_MAIN,
    FIELD_EFFECT_START, HAND_EFFECT_START, HATCH, MAX_FIELD_SLOTS, MOVE_FROM_BREEDING, PASS,
    PLAY_HAND_START, TARGETS_PER_ATTACKER,
};
use crate::card_data::CardData;
use crate::card_registry::CardRegistry;
use crate::card_source::CardSource;
use crate::count_choice::CountChoiceOperation;
use crate::enums::{EffectSourceKind, EffectTiming, GamePhase, ModifierType, PlayerId};
use crate::floating_modifier::FloatingMassModifier;
use crate::game::Game;
use digimon_dsl::compiled::{CompiledPlayerRef, CompiledPredicate};
use crate::game_actions::CostReductionKind;
use crate::owned_card_choice::{CardChoiceOperation, CardChoiceZone};
use crate::permanent::{Permanent, PermanentHandle};
use crate::player::Player;
use crate::selection::AttackTarget;
use crate::tensor::DP_NORM;
use crate::tensor_profiles::standard::v3 as layout;

#[derive(Default, Clone, Copy)]
pub(super) struct PermTriggerFlags {
    pub when_attacking_ready: bool,
    pub reactive_ready: bool,
    pub cost_reduction_ready: bool,
    pub end_or_start_ready: bool,
    pub sec_loss_reaction_ready: bool,
    pub tamer_trash_reaction_ready: bool,
}

pub fn build_tensor_standard_v3(
    game: &Game,
    player_id: PlayerId,
    registry: &CardRegistry,
) -> Vec<f32> {
    let mask = crate::action::build_action_mask(game, player_id);
    build_tensor_standard_v3_with_mask(game, player_id, registry, &mask)
}

pub(crate) fn build_tensor_standard_v3_with_mask(
    game: &Game,
    player_id: PlayerId,
    registry: &CardRegistry,
    mask: &[f32],
) -> Vec<f32> {
    build_tensor_standard_v3_with_readiness(game, player_id, registry, mask).0
}

pub(super) fn build_tensor_standard_v3_with_readiness(
    game: &Game,
    player_id: PlayerId,
    registry: &CardRegistry,
    mask: &[f32],
) -> (Vec<f32>, [PermTriggerFlags; layout::PERMANENT_ROW_COUNT]) {
    let mut tensor = vec![0.0f32; layout::TENSOR_SIZE];
    let mut readiness = [PermTriggerFlags::default(); layout::PERMANENT_ROW_COUNT];
    let opponent_id = game.next_clockwise(player_id);

    write_global_features(&mut tensor, game, player_id, mask);
    write_player_summary(&mut tensor, game, player_id, 0, player_id);
    write_player_summary(&mut tensor, game, player_id, 1, opponent_id);
    write_active_lingering_effects(&mut tensor, game, registry, player_id, opponent_id);
    write_permanent_table(
        &mut tensor,
        &mut readiness,
        game,
        registry,
        player_id,
        0,
        player_id,
        mask,
    );
    write_permanent_table(
        &mut tensor,
        &mut readiness,
        game,
        registry,
        player_id,
        1,
        opponent_id,
        &[],
    );
    write_own_hand(&mut tensor, game, registry, player_id, mask);
    write_known_zone_cards(&mut tensor, game, registry, player_id, opponent_id);
    write_pending_choice_features(&mut tensor, game, registry, player_id);
    write_own_original_decklist(&mut tensor, game, player_id, registry);

    (tensor, readiness)
}

fn write_global_features(t: &mut [f32], game: &Game, observer: PlayerId, mask: &[f32]) {
    let base = layout::OFF_GLOBAL_FEATURES;
    t[base + layout::GLOBAL_TENSOR_VERSION_OFFSET] = layout::TENSOR_VERSION as f32;
    t[base + layout::GLOBAL_TURN_COUNT_OFFSET] = (game.turn_count as f32 / 30.0).min(1.0);
    t[base + layout::GLOBAL_RELATIVE_MEMORY_OFFSET] = if game.turn_player() == observer {
        game.memory
    } else {
        -game.memory
    } as f32
        / 10.0;
    t[base + layout::GLOBAL_CAN_HATCH_OFFSET] = mask.get(HATCH as usize).copied().unwrap_or(0.0);
    t[base + layout::GLOBAL_CAN_MOVE_FROM_BREEDING_OFFSET] =
        mask.get(MOVE_FROM_BREEDING as usize).copied().unwrap_or(0.0);
    t[base + layout::GLOBAL_CAN_PASS_OFFSET] = mask.get(PASS as usize).copied().unwrap_or(0.0);
    let legal_count = mask.iter().filter(|&&m| m > 0.5).count();
    t[base + layout::GLOBAL_LEGAL_ACTION_COUNT_OFFSET] = (legal_count as f32 / 64.0).min(1.0);
    t[base + layout::GLOBAL_IS_TURN_1_OFFSET] = bool_f32(game.turn_count <= 1);

    let phase_idx = game.current_phase.tensor_value() as usize;
    if phase_idx < 20 {
        t[base + layout::GLOBAL_PHASE_ONE_HOT_START + phase_idx] = 1.0;
    }
    t[base + layout::GLOBAL_TURN_PLAYER_OFFSET] = relative_player(game.turn_player(), observer);
    t[base + layout::GLOBAL_GAME_OVER_OFFSET] = bool_f32(game.game_over);
    if let Some(winner) = game.winner {
        t[base + layout::GLOBAL_WINNER_OFFSET] = relative_player(winner, observer);
    }

    if let Some(sel) = game.pending_selection.as_ref() {
        t[base + layout::GLOBAL_HAS_PENDING_SELECTION_OFFSET] = 1.0;
        t[base + layout::GLOBAL_SELECTING_PLAYER_OFFSET] =
            relative_player(sel.selecting_player, observer);
        if observer == sel.selecting_player {
            t[base + layout::GLOBAL_SELECTION_OPTIONAL_OFFSET] = bool_f32(sel.is_optional);
            t[base + layout::GLOBAL_SELECTION_VALID_COUNT_OFFSET] =
                (sel.valid_action_ids.len() as f32 / layout::PENDING_CHOICE_ROWS as f32).min(1.0);
        }
    }

    if let Some(atk) = game.pending_attack.as_ref() {
        t[base + layout::GLOBAL_IN_COMBAT_OFFSET] = 1.0;
        t[base + layout::GLOBAL_ATTACKER_OWNER_OFFSET] =
            relative_player(atk.attacker.player, observer);
        t[base + layout::GLOBAL_ATTACKER_SLOT_OFFSET] = atk.attacker.index as f32 / 14.0;
        t[base + layout::GLOBAL_IS_BLOCKED_OFFSET] = bool_f32(atk.is_blocked);
        t[base + layout::GLOBAL_IS_VORTEX_OR_OVERCLOCK_OFFSET] =
            bool_f32(atk.is_vortex || atk.is_overclock);
        t[base + layout::GLOBAL_IN_BLOCK_OR_COUNTER_OFFSET] = bool_f32(matches!(
            game.current_phase,
            GamePhase::BlockTiming | GamePhase::CounterTiming
        ));
        t[base + layout::GLOBAL_IN_ALLIANCE_OFFSET] =
            bool_f32(game.current_phase == GamePhase::AllianceTiming);

        let attacker_dp = game.effective_dp(atk.attacker).unwrap_or(0);
        t[base + layout::GLOBAL_ATTACKER_DP_OFFSET] = attacker_dp as f32 / DP_NORM;

        let sa_delta = game.security_attack_keyword_bonus(atk.attacker)
            + game.dynamic_security_attack_aura_bonus(atk.attacker).unwrap_or(0)
            + game.modifiers.sum(atk.attacker, ModifierType::SecurityAttackChange);
        let checks = (1 + sa_delta).max(0);
        t[base + layout::GLOBAL_ATTACKER_SECURITY_CHECKS_OFFSET] =
            (checks as f32 / 5.0).clamp(0.0, 2.0);

        match atk.effective_target {
            AttackTarget::Player(_) => {
                t[base + layout::GLOBAL_DEFENDER_IS_SECURITY_OFFSET] = 1.0;
            }
            AttackTarget::Digimon(def_h) => {
                if !atk.effective_target_removed {
                    t[base + layout::GLOBAL_DEFENDER_SLOT_OFFSET] = def_h.index as f32 / 14.0;
                    let defender_dp = game.effective_dp(def_h).unwrap_or(0);
                    t[base + layout::GLOBAL_DEFENDER_DP_OFFSET] = defender_dp as f32 / DP_NORM;
                    t[base + layout::GLOBAL_COMBAT_DP_ADVANTAGE_OFFSET] =
                        (attacker_dp - defender_dp) as f32 / DP_NORM;
                }
            }
        }
    }
}

fn write_player_summary(
    t: &mut [f32],
    game: &Game,
    observer: PlayerId,
    row: usize,
    player_id: PlayerId,
) {
    let player = game.player(player_id);
    let base = layout::OFF_PLAYER_SUMMARY + row * layout::PLAYER_SUMMARY_ROW_SIZE;
    t[base + layout::PLAYER_DECK_OFFSET] = player.deck.len() as f32 / 60.0;
    t[base + layout::PLAYER_EGG_DECK_OFFSET] = player.digitama_deck.len() as f32 / 10.0;
    t[base + layout::PLAYER_HAND_OFFSET] = player.hand.len() as f32 / 30.0;
    t[base + layout::PLAYER_SECURITY_OFFSET] = player.security.len() as f32 / 10.0;
    t[base + layout::PLAYER_TRASH_OFFSET] = player.trash.len() as f32 / 60.0;
    t[base + layout::PLAYER_BATTLE_COUNT_OFFSET] = player.battle_area.len() as f32 / 14.0;
    t[base + layout::PLAYER_HAS_BREEDING_OFFSET] = bool_f32(player.breeding_area.is_some());
    t[base + layout::PLAYER_RELATIVE_ID_OFFSET] = relative_player(player_id, observer);

    let m = &game.modifiers;
    let mut cannot_gain_mem_except_tamer = false;
    let mut cannot_gain_mem = false;
    let mut cannot_reduce_cost = false;
    let mut cannot_play_digimon_by_eff = false;
    let mut cannot_play_tamer_by_eff = false;
    let mut cannot_play_from_hand = false;
    let mut cannot_play_from_trash = false;
    let mut cannot_reduce_play_cost = false;
    let mut cannot_reduce_evo_cost = false;
    let mut cannot_draw_by_eff = false;
    let mut cannot_add_sec = false;
    let mut cannot_reduce_opp_sec = false;
    let mut dp_cap_max: Option<i32> = None;
    let mut cannot_use_options = false;
    let mut cannot_act_on_play = false;
    let mut cannot_act_wd = false;
    let mut cannot_act_wa = false;
    let mut cannot_act_main_or_sec = false;
    let mut cannot_evo_or_trash_sec = false;
    let mut cannot_unsuspend_phase = false;

    for entry in m.player_modifiers_iter(player_id) {
        match entry.modifier {
            ModifierType::CannotGainMemoryExceptFromTamers => {
                cannot_gain_mem_except_tamer = true;
                cannot_gain_mem = true;
            }
            ModifierType::CannotGainMemoryByEffect | ModifierType::CannotAddMemory => {
                cannot_gain_mem = true;
            }
            ModifierType::CannotReduceCost => {
                cannot_reduce_cost = true;
            }
            ModifierType::CannotPlayDigimonByEffect => cannot_play_digimon_by_eff = true,
            ModifierType::CannotPlayTamerByEffect => cannot_play_tamer_by_eff = true,
            ModifierType::CannotPlayFromHand => cannot_play_from_hand = true,
            ModifierType::CannotPlayFromTrash => cannot_play_from_trash = true,
            ModifierType::CannotReducePlayCost => cannot_reduce_play_cost = true,
            ModifierType::CannotReduceDigivolveCost => cannot_reduce_evo_cost = true,
            ModifierType::CannotDrawByEffect => cannot_draw_by_eff = true,
            ModifierType::CannotAddSecurityByEffect | ModifierType::CannotAddSecurity => {
                cannot_add_sec = true;
            }
            ModifierType::CannotReduceOpponentSecurity => cannot_reduce_opp_sec = true,
            ModifierType::CannotPlayDigimonWithDPAtMost => {
                dp_cap_max = Some(dp_cap_max.map_or(entry.value, |cur| cur.max(entry.value)));
            }
            ModifierType::CannotUseOptionCards => cannot_use_options = true,
            ModifierType::CannotActivateOnPlayEffects => cannot_act_on_play = true,
            ModifierType::CannotActivateWhenDigivolvingEffects => cannot_act_wd = true,
            ModifierType::CannotActivateWhenAttackingEffects => cannot_act_wa = true,
            ModifierType::CannotActivateMainEffects
            | ModifierType::CannotActivateSecurityEffects => cannot_act_main_or_sec = true,
            ModifierType::CannotDigivolveDigimonByEffect
            | ModifierType::CannotTrashOpponentSecurity => cannot_evo_or_trash_sec = true,
            ModifierType::CannotUnsuspendInUnsuspendPhase => cannot_unsuspend_phase = true,
            _ => {}
        }
    }

    if !cannot_reduce_cost && !cannot_reduce_evo_cost {
        let opp_id = game.next_clockwise(player_id);
        cannot_reduce_evo_cost =
            m.player_has(opp_id, ModifierType::OpponentCannotReduceDigivolveCost);
    }

    t[base + layout::PLAYER_MOD_CANNOT_GAIN_MEMORY_OFFSET] = bool_f32(cannot_gain_mem);
    t[base + layout::PLAYER_MOD_CANNOT_GAIN_MEMORY_EXCEPT_TAMERS_OFFSET] =
        bool_f32(cannot_gain_mem_except_tamer);
    t[base + layout::PLAYER_MOD_CANNOT_PLAY_DIGIMON_BY_EFFECT_OFFSET] =
        bool_f32(cannot_play_digimon_by_eff);
    t[base + layout::PLAYER_MOD_CANNOT_PLAY_TAMER_BY_EFFECT_OFFSET] =
        bool_f32(cannot_play_tamer_by_eff);
    t[base + layout::PLAYER_MOD_CANNOT_PLAY_FROM_HAND_OFFSET] = bool_f32(cannot_play_from_hand);
    t[base + layout::PLAYER_MOD_CANNOT_PLAY_FROM_TRASH_OFFSET] = bool_f32(cannot_play_from_trash);
    t[base + layout::PLAYER_MOD_CANNOT_REDUCE_PLAY_COST_OFFSET] =
        bool_f32(cannot_reduce_cost || cannot_reduce_play_cost);
    t[base + layout::PLAYER_MOD_CANNOT_REDUCE_DIGIVOLVE_COST_OFFSET] =
        bool_f32(cannot_reduce_cost || cannot_reduce_evo_cost);
    t[base + layout::PLAYER_MOD_CANNOT_DRAW_BY_EFFECT_OFFSET] = bool_f32(cannot_draw_by_eff);
    t[base + layout::PLAYER_MOD_CANNOT_ADD_SECURITY_OFFSET] = bool_f32(cannot_add_sec);
    t[base + layout::PLAYER_MOD_CANNOT_REDUCE_OPP_SECURITY_OFFSET] =
        bool_f32(cannot_reduce_opp_sec);
    if let Some(dp_cap) = dp_cap_max {
        t[base + layout::PLAYER_MOD_CANNOT_PLAY_DIGIMON_DP_CAP_OFFSET] =
            ((dp_cap.max(0) as f32) / DP_NORM).max(0.05).min(2.0);
    }
    t[base + layout::PLAYER_MOD_CANNOT_USE_OPTION_CARDS_OFFSET] = bool_f32(cannot_use_options);
    t[base + layout::PLAYER_MOD_CANNOT_ACTIVATE_ON_PLAY_OFFSET] = bool_f32(cannot_act_on_play);
    t[base + layout::PLAYER_MOD_CANNOT_ACTIVATE_WHEN_DIGIVOLVING_OFFSET] = bool_f32(cannot_act_wd);
    t[base + layout::PLAYER_MOD_CANNOT_ACTIVATE_WHEN_ATTACKING_OFFSET] = bool_f32(cannot_act_wa);
    t[base + layout::PLAYER_MOD_CANNOT_ACTIVATE_MAIN_OR_SEC_OFFSET] =
        bool_f32(cannot_act_main_or_sec);
    t[base + layout::PLAYER_MOD_CANNOT_DIGIVOLVE_OR_TRASH_SEC_OFFSET] =
        bool_f32(cannot_evo_or_trash_sec);
    t[base + layout::PLAYER_MOD_CANNOT_UNSUSPEND_PHASE_OFFSET] = bool_f32(cannot_unsuspend_phase);

    let floating_dp_sum: i32 = game
        .floating_mass_modifiers
        .iter()
        .filter(|fm| {
            fm.modifier == ModifierType::ChangeDp
                && fm.keyword.is_none()
                && floating_affects_player(game, fm, player_id)
        })
        .map(|fm| fm.value)
        .sum();
    t[base + layout::PLAYER_FLOATING_DP_DELTA_OFFSET] =
        (floating_dp_sum as f32 / DP_NORM).clamp(-2.0, 2.0);
}

fn predicate_target_owner(pred: &CompiledPredicate) -> Option<CompiledPlayerRef> {
    if pred.owner.is_some() {
        return pred.owner;
    }
    pred.all_of.iter().find_map(predicate_target_owner)
}

fn floating_target_player(game: &Game, fm: &FloatingMassModifier) -> Option<PlayerId> {
    match predicate_target_owner(&fm.filter) {
        Some(CompiledPlayerRef::You) => Some(fm.source_player),
        Some(CompiledPlayerRef::Opponent) => Some(game.next_clockwise(fm.source_player)),
        Some(CompiledPlayerRef::Active) => Some(game.turn_player()),
        Some(CompiledPlayerRef::Any) | None => None,
    }
}

fn floating_affects_player(game: &Game, fm: &FloatingMassModifier, player_id: PlayerId) -> bool {
    match floating_target_player(game, fm) {
        Some(target) => target == player_id,
        None => true,
    }
}

fn write_active_lingering_effects(
    t: &mut [f32],
    game: &Game,
    registry: &CardRegistry,
    observer: PlayerId,
    opponent: PlayerId,
) {
    let mut row = 0usize;

    for fm in &game.floating_mass_modifiers {
        if row >= layout::LINGERING_EFFECT_ROWS {
            break;
        }
        let base = layout::OFF_ACTIVE_LINGERING_EFFECTS + row * layout::LINGERING_EFFECT_ROW_SIZE;
        t[base + layout::LINGERING_PRESENT_OFFSET] = 1.0;
        t[base + layout::LINGERING_SOURCE_CARD_ID_OFFSET] = game
            .card_data_for_handle(fm.source_card)
            .map(|c| registry.get_index(&c.card_id) as f32)
            .unwrap_or(0.0);
        t[base + layout::LINGERING_SOURCE_PLAYER_OFFSET] =
            relative_player(fm.source_player, observer);
        t[base + layout::LINGERING_AFFECTS_SIDE_OFFSET] = match floating_target_player(game, fm) {
            Some(p) if p == observer => 1.0,
            Some(p) if p == opponent => -1.0,
            _ => 0.0,
        };
        if fm.modifier == ModifierType::ChangeDp && fm.keyword.is_none() {
            t[base + layout::LINGERING_DP_DELTA_OFFSET] =
                (fm.value as f32 / DP_NORM).clamp(-2.0, 2.0);
        }
        let is_immunity_or_prot = fm.effect_immunity.is_some()
            || matches!(
                fm.modifier,
                ModifierType::CannotBeAffected
                    | ModifierType::ImmunityToOpponentEffects
                    | ModifierType::CannotBeDestroyed
                    | ModifierType::CannotBeDestroyedByBattle
                    | ModifierType::CannotBeDestroyedByEffect
                    | ModifierType::CannotBeRemoved
                    | ModifierType::CannotBeReturnedToHand
                    | ModifierType::CannotBeReturnedToDeck
                    | ModifierType::CannotBeDeDigivolved
                    | ModifierType::ImmuneFromDPMinus
                    | ModifierType::ImmuneFromStackTrashing
                    | ModifierType::ImmuneFromStackReturn
            );
        let is_restriction = matches!(
            fm.modifier,
            ModifierType::CannotAttack
                | ModifierType::CannotBlock
                | ModifierType::CannotSuspend
                | ModifierType::CannotUnsuspend
                | ModifierType::CannotUnsuspendInUnsuspendPhase
                | ModifierType::CannotDigivolve
                | ModifierType::CannotBeBlocked
                | ModifierType::CannotActivateOnPlayEffects
                | ModifierType::CannotActivateMainEffects
                | ModifierType::CannotActivateWhenDigivolvingEffects
                | ModifierType::CannotActivateWhenAttackingEffects
                | ModifierType::DisableEffect
        ) || (fm.modifier == ModifierType::SecurityAttackChange && fm.value < 0);
        t[base + layout::LINGERING_IS_IMMUNITY_OR_PROTECTION_OFFSET] =
            bool_f32(is_immunity_or_prot);
        t[base + layout::LINGERING_IS_RESTRICTION_OR_TRIGGER_OFFSET] = bool_f32(is_restriction);
        t[base + layout::LINGERING_TURNS_REMAINING_OFFSET] =
            ((1u32 + u32::from(fm.pending_skips)) as f32 / 2.0).min(1.0);
        row += 1;
    }

    for dt in &game.modifiers.dynamic_triggered {
        if row >= layout::LINGERING_EFFECT_ROWS {
            break;
        }
        let base = layout::OFF_ACTIVE_LINGERING_EFFECTS + row * layout::LINGERING_EFFECT_ROW_SIZE;
        t[base + layout::LINGERING_PRESENT_OFFSET] = 1.0;
        t[base + layout::LINGERING_SOURCE_CARD_ID_OFFSET] = game
            .card_data_for_handle(dt.grant.source_card)
            .map(|c| registry.get_index(&c.card_id) as f32)
            .unwrap_or(0.0);
        t[base + layout::LINGERING_SOURCE_PLAYER_OFFSET] =
            relative_player(dt.grant.source_player, observer);
        let target_side = game.next_clockwise(dt.grant.source_player);
        t[base + layout::LINGERING_AFFECTS_SIDE_OFFSET] = relative_player(target_side, observer);
        t[base + layout::LINGERING_IS_RESTRICTION_OR_TRIGGER_OFFSET] = 1.0;
        t[base + layout::LINGERING_TURNS_REMAINING_OFFSET] =
            ((1u32 + u32::from(dt.pending_skips)) as f32 / 2.0).min(1.0);
        row += 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn write_permanent_table(
    t: &mut [f32],
    readiness: &mut [PermTriggerFlags; layout::PERMANENT_ROW_COUNT],
    game: &Game,
    registry: &CardRegistry,
    observer: PlayerId,
    player_row: usize,
    player_id: PlayerId,
    action_mask: &[f32],
) {
    let player = game.player(player_id);
    for (slot, permanent) in player.battle_area.iter().take(14).enumerate() {
        let handle = PermanentHandle {
            player: player_id,
            index: slot as u8,
        };
        let row_idx = player_row * layout::PERMANENT_SLOTS_PER_PLAYER + slot;
        readiness[row_idx] = write_permanent_row(
            t,
            permanent_base(player_row, slot),
            game,
            registry,
            observer,
            player_id,
            action_mask,
            slot,
            permanent,
            Some(handle),
            false,
        );
    }
    if let Some(permanent) = player.breeding_area.as_ref() {
        let row_idx = player_row * layout::PERMANENT_SLOTS_PER_PLAYER + 14;
        readiness[row_idx] = write_permanent_row(
            t,
            permanent_base(player_row, 14),
            game,
            registry,
            observer,
            player_id,
            action_mask,
            14,
            permanent,
            None,
            true,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn write_permanent_row(
    t: &mut [f32],
    base: usize,
    game: &Game,
    registry: &CardRegistry,
    observer: PlayerId,
    controller: PlayerId,
    action_mask: &[f32],
    slot: usize,
    permanent: &Permanent,
    handle: Option<PermanentHandle>,
    is_breeding: bool,
) -> PermTriggerFlags {
    let top = permanent.top_card();
    t[base + layout::PERM_PRESENT_OFFSET] = 1.0;
    t[base + layout::PERM_OWNER_OFFSET] = relative_player(controller, observer);
    t[base + layout::PERM_IS_BATTLE_OFFSET] = bool_f32(!is_breeding);
    t[base + layout::PERM_IS_BREEDING_OFFSET] = bool_f32(is_breeding);
    t[base + layout::PERM_TOP_CARD_ID_OFFSET] =
        registry.index_for_card_data(&game.card_data[top.data_index]) as f32;

    let base_dp = permanent.base_dp(&game.card_data).unwrap_or(0);
    let eff_dp = handle.and_then(|h| game.effective_dp(h)).unwrap_or(base_dp);
    t[base + layout::PERM_BASE_DP_OFFSET] = base_dp as f32 / DP_NORM;
    t[base + layout::PERM_EFFECTIVE_DP_OFFSET] = eff_dp as f32 / DP_NORM;
    t[base + layout::PERM_DP_MODIFIER_DELTA_OFFSET] = (eff_dp - base_dp) as f32 / DP_NORM;
    t[base + layout::PERM_SUSPENDED_OFFSET] = bool_f32(permanent.is_suspended);
    t[base + layout::PERM_SOURCE_COUNT_OFFSET] =
        permanent.card_sources.len() as f32 / layout::PERM_MAX_SOURCES as f32;

    let facedown_count = permanent.card_sources.iter().filter(|s| s.face_down).count();
    t[base + layout::PERM_FACEDOWN_SOURCE_COUNT_OFFSET] =
        (facedown_count as f32 / layout::PERM_MAX_SOURCES as f32).min(1.0);
    t[base + layout::PERM_HAS_FACEDOWN_SOURCE_OFFSET] = bool_f32(facedown_count > 0);

    t[base + layout::PERM_LINKED_COUNT_OFFSET] = permanent.linked_cards.len() as f32 / 5.0;
    let mut visible_linked = permanent.linked_cards.iter().filter(|c| !c.face_down);
    if let Some(l0) = visible_linked.next() {
        t[base + layout::PERM_LINKED_CARD_ID_0_OFFSET] =
            registry.index_for_card_data(&game.card_data[l0.data_index]) as f32;
    }
    if let Some(l1) = visible_linked.next() {
        t[base + layout::PERM_LINKED_CARD_ID_1_OFFSET] =
            registry.index_for_card_data(&game.card_data[l1.data_index]) as f32;
    }

    let age = game.turn_count.saturating_sub(permanent.turn_played);
    let placed_this_turn = permanent.turn_played == game.turn_count;
    t[base + layout::PERM_TURN_PLAYED_DELTA_OFFSET] = (age.min(5) as f32) / 5.0;
    t[base + layout::PERM_PLACED_THIS_TURN_OFFSET] = bool_f32(placed_this_turn);

    let has_delay = !is_breeding && permanent_has_delay(game, permanent);
    t[base + layout::PERM_DELAY_ARMED_OFFSET] =
        bool_f32(has_delay && permanent.turn_played < game.turn_count);

    // Sources (12 x 3) + OPT/DP stack contributions
    for (source_idx, source) in permanent
        .card_sources
        .iter()
        .take(layout::PERM_MAX_SOURCES)
        .enumerate()
    {
        if !source.face_down {
            let sbase =
                base + layout::PERM_SOURCE_START_OFFSET + source_idx * layout::PERM_SOURCE_ENTRY_SIZE;
            t[sbase + layout::PERM_SOURCE_CARD_ID_OFFSET] =
                registry.index_for_card_data(&game.card_data[source.data_index]) as f32;
        }
    }

    let mut trigger_flags = PermTriggerFlags::default();
    if let Some(h) = handle {
        let adopted = game.succession_source_indices(h);
        trigger_flags = write_stack_effect_features(t, base, game, h, permanent, &adopted);

        let is_digimon = permanent.is_digimon_for_rules(&game.card_data, &game.modifiers, h);
        let eff_level = permanent
            .level_for_rules(&game.card_data, &game.modifiers, h)
            .unwrap_or(0);
        t[base + layout::PERM_EFFECTIVE_LEVEL_OFFSET] = eff_level as f32 / 7.0;
        t[base + layout::PERM_IS_DIGIMON_NOW_OFFSET] = bool_f32(is_digimon);

        let kw_bits = game.v3_keyword_bits(h, &adopted);
        let has_rush = (kw_bits & (1 << 1)) != 0;
        t[base + layout::PERM_SUMMONING_SICK_OFFSET] =
            bool_f32(is_digimon && placed_this_turn && !has_rush);

        // Single-pass scan over all currently-applying permanent modifiers.
        let mut sa_mod_sum = 0i32;
        let mut cannot_attack = false;
        let mut cannot_block = false;
        let mut cannot_unsuspend_phase = false;
        let mut cannot_be_deleted_battle = false;
        let mut cannot_be_deleted_effect = false;
        let mut immune_opp = false;
        let mut can_attack_unsuspended = false;
        let mut cannot_be_blocked = false;
        let mut cannot_suspend = false;
        let mut cannot_digivolve = false;
        let mut cannot_act_wd = false;
        let mut cannot_act_wa = false;
        let mut cannot_act_other = false;
        let mut cannot_be_atk_or_tgt = false;
        let mut removal_or_stack_prot = false;

        for e in game.modifiers.permanent_modifiers_iter(h) {
            match e.modifier {
                ModifierType::SecurityAttackChange => sa_mod_sum += e.value,
                ModifierType::CannotAttack => cannot_attack = true,
                ModifierType::CannotSuspend => {
                    cannot_attack = true;
                    cannot_suspend = true;
                }
                ModifierType::CannotBlock => cannot_block = true,
                ModifierType::CannotUnsuspendInUnsuspendPhase => cannot_unsuspend_phase = true,
                ModifierType::CannotBeDestroyed => {
                    cannot_be_deleted_battle = true;
                    cannot_be_deleted_effect = true;
                }
                ModifierType::CannotBeDestroyedByBattle => cannot_be_deleted_battle = true,
                ModifierType::CannotBeDestroyedByEffect => cannot_be_deleted_effect = true,
                ModifierType::CannotBeAffected | ModifierType::ImmunityToOpponentEffects => {
                    immune_opp = true;
                }
                ModifierType::CanAttackUnsuspended
                | ModifierType::CanAttackUnsuspendedWithFewerSources => {
                    can_attack_unsuspended = true;
                }
                ModifierType::CannotBeBlocked | ModifierType::CannotBeBlockedByNoSources => {
                    cannot_be_blocked = true;
                }
                ModifierType::CannotDigivolve
                | ModifierType::CanOnlyDigivolveInto
                | ModifierType::CanOnlyDigivolveIntoNameContaining
                | ModifierType::CannotDigivolveAsTamer => cannot_digivolve = true,
                ModifierType::CannotActivateWhenDigivolvingEffects => cannot_act_wd = true,
                ModifierType::CannotActivateWhenAttackingEffects => cannot_act_wa = true,
                ModifierType::CannotActivateOnPlayEffects
                | ModifierType::CannotActivateMainEffects => cannot_act_other = true,
                ModifierType::DisableEffect => match e.disable_effect_timing {
                    Some(EffectTiming::WhenDigivolving) => cannot_act_wd = true,
                    Some(EffectTiming::WhenAttacking) => cannot_act_wa = true,
                    _ => cannot_act_other = true,
                },
                ModifierType::CannotBeAttackedBySecurityAttackChanged
                | ModifierType::CannotAttackTarget
                | ModifierType::CannotBeSelectedByEffect => cannot_be_atk_or_tgt = true,
                ModifierType::CannotBeRemoved
                | ModifierType::CannotBeReturnedToHand
                | ModifierType::CannotBeReturnedToDeck
                | ModifierType::CannotBeDeDigivolved
                | ModifierType::ImmuneFromDPMinus
                | ModifierType::ImmuneFromStackTrashing
                | ModifierType::ImmuneFromStackReturn => removal_or_stack_prot = true,
                _ => {}
            }
        }

        let sa_delta = game.security_attack_keyword_bonus(h)
            + game.dynamic_security_attack_aura_bonus(h).unwrap_or(0)
            + sa_mod_sum;
        t[base + layout::PERM_EFFECTIVE_SA_DELTA_OFFSET] =
            (sa_delta as f32 / 5.0).clamp(-2.0, 2.0);

        if let Some(atk) = game.pending_attack.as_ref() {
            if atk.attacker == h {
                t[base + layout::PERM_IS_CURRENT_ATTACKER_OFFSET] = 1.0;
            }
            if !atk.effective_target_removed {
                if let AttackTarget::Digimon(def_h) = atk.effective_target {
                    if def_h == h {
                        t[base + layout::PERM_IS_CURRENT_DEFENDER_OFFSET] = 1.0;
                    }
                }
            }
        }

        let cannot_unsuspend = cannot_unsuspend_phase || game.cannot_unsuspend(h);

        t[base + layout::PERM_MOD_CANNOT_ATTACK_OFFSET] = bool_f32(cannot_attack);
        t[base + layout::PERM_MOD_CANNOT_BLOCK_OFFSET] = bool_f32(cannot_block);
        t[base + layout::PERM_MOD_CANNOT_UNSUSPEND_OFFSET] = bool_f32(cannot_unsuspend);
        t[base + layout::PERM_MOD_CANNOT_BE_DELETED_BATTLE_OFFSET] =
            bool_f32(cannot_be_deleted_battle);
        t[base + layout::PERM_MOD_CANNOT_BE_DELETED_EFFECT_OFFSET] =
            bool_f32(cannot_be_deleted_effect);
        t[base + layout::PERM_MOD_IMMUNE_OPP_EFFECTS_OFFSET] = bool_f32(immune_opp);
        t[base + layout::PERM_MOD_CAN_ATTACK_UNSUSPENDED_OFFSET] =
            bool_f32(can_attack_unsuspended);
        t[base + layout::PERM_MOD_CANNOT_BE_BLOCKED_OFFSET] = bool_f32(cannot_be_blocked);

        t[base + layout::PERM_KW_BLOCKER_OFFSET] = bool_f32((kw_bits & (1 << 0)) != 0);
        t[base + layout::PERM_KW_RUSH_OFFSET] = bool_f32(has_rush);
        t[base + layout::PERM_KW_JAMMING_OFFSET] = bool_f32((kw_bits & (1 << 2)) != 0);
        t[base + layout::PERM_KW_PIERCING_OFFSET] = bool_f32((kw_bits & (1 << 3)) != 0);
        t[base + layout::PERM_KW_REBOOT_OFFSET] = bool_f32((kw_bits & (1 << 4)) != 0);
        t[base + layout::PERM_KW_ALLIANCE_OFFSET] = bool_f32((kw_bits & (1 << 5)) != 0);
        t[base + layout::PERM_KW_RAID_OFFSET] = bool_f32((kw_bits & (1 << 6)) != 0);
        t[base + layout::PERM_KW_COLLISION_OFFSET] = bool_f32((kw_bits & (1 << 7)) != 0);
        t[base + layout::PERM_KW_VORTEX_OR_OVERCLOCK_OFFSET] =
            bool_f32((kw_bits & ((1 << 8) | (1 << 9))) != 0);

        t[base + layout::PERM_MOD_CANNOT_SUSPEND_OFFSET] = bool_f32(cannot_suspend);
        t[base + layout::PERM_MOD_CANNOT_DIGIVOLVE_OFFSET] = bool_f32(cannot_digivolve);
        t[base + layout::PERM_MOD_CANNOT_ACTIVATE_WHEN_DIGIVOLVING_OFFSET] =
            bool_f32(cannot_act_wd);
        t[base + layout::PERM_MOD_CANNOT_ACTIVATE_WHEN_ATTACKING_OFFSET] = bool_f32(cannot_act_wa);
        t[base + layout::PERM_MOD_CANNOT_ACTIVATE_OTHER_EFFECTS_OFFSET] =
            bool_f32(cannot_act_other);
        t[base + layout::PERM_MOD_CANNOT_BE_ATTACKED_OR_TARGETED_OFFSET] =
            bool_f32(cannot_be_atk_or_tgt);
        t[base + layout::PERM_MOD_REMOVAL_OR_STACK_PROTECTED_OFFSET] =
            bool_f32(removal_or_stack_prot);
        t[base + layout::PERM_GRANTED_TRIGGERED_COUNT_OFFSET] =
            (game.modifiers.granted_triggered_count(h) as f32 / 4.0).min(1.0);
    } else {
        // Breeding permanent static level / digimon flag
        let lvl = permanent.level(&game.card_data).unwrap_or(0);
        t[base + layout::PERM_EFFECTIVE_LEVEL_OFFSET] = lvl as f32 / 7.0;
        t[base + layout::PERM_IS_DIGIMON_NOW_OFFSET] = bool_f32(lvl >= 3);
    }

    // Per-permanent legal affordances (observer's own slots only)
    if !action_mask.is_empty() {
        if !is_breeding {
            t[base + layout::PERM_CAN_ATTACK_OFFSET] = can_attack_from_slot(action_mask, slot);
        }
        let eff_base = FIELD_EFFECT_START as usize + slot * EFFECTS_PER_PERMANENT as usize;
        let main_idx = eff_base + FIELD_EFFECT_SLOT_FOR_MAIN as usize;
        let link_idx = eff_base + FIELD_EFFECT_SLOT_FOR_LINK as usize;
        t[base + layout::PERM_CAN_ACTIVATE_FIELD_MAIN_OFFSET] =
            action_mask.get(main_idx).copied().unwrap_or(0.0);
        t[base + layout::PERM_CAN_LINK_FROM_SLOT_OFFSET] =
            action_mask.get(link_idx).copied().unwrap_or(0.0);
        let other_legal = (0..EFFECTS_PER_PERMANENT as usize).any(|sub| {
            sub != FIELD_EFFECT_SLOT_FOR_MAIN as usize
                && sub != FIELD_EFFECT_SLOT_FOR_LINK as usize
                && action_mask.get(eff_base + sub).copied().unwrap_or(0.0) > 0.5
        });
        t[base + layout::PERM_CAN_ACTIVATE_FIELD_OTHER_OFFSET] = bool_f32(other_legal);
        if is_breeding {
            t[base + layout::PERM_CAN_PROMOTE_IF_BREEDING_OFFSET] =
                action_mask.get(MOVE_FROM_BREEDING as usize).copied().unwrap_or(0.0);
        }
    }
    trigger_flags
}

fn classify_trigger_readiness(flags: &mut PermTriggerFlags, timing: EffectTiming) {
    use EffectTiming::*;
    match timing {
        WhenAttacking | OnAttack | OnAllyAttack => flags.when_attacking_ready = true,
        OnLoseSecurity | OnOwnSecurityRemoved => {
            flags.reactive_ready = true;
            flags.sec_loss_reaction_ready = true;
        }
        OnDigivolutionCardTrashed => {
            flags.reactive_ready = true;
            flags.tamer_trash_reaction_ready = true;
        }
        OnOpponentSecurityRemoved
        | OnDiscardSecurity
        | OnSecurityCheck
        | OnSuspend
        | OnUnsuspend
        | OnAddToHand
        | OnEnterFieldAnyone
        | OnAllyPlayed
        | OnAnyDeletion
        | OnTopCardTrashed
        | OnLink
        | OnLinkedCardTrashed
        | OnMove => flags.reactive_ready = true,
        BeforePayCost | BeforePayCostObserve => flags.cost_reduction_ready = true,
        EndOfYourTurn
        | EndOfOpponentsTurn
        | StartOfYourMainPhase
        | StartOfYourTurn
        | MainOnField => flags.end_or_start_ready = true,
        _ => {}
    }
}

fn write_stack_effect_features(
    t: &mut [f32],
    base: usize,
    game: &Game,
    handle: PermanentHandle,
    permanent: &Permanent,
    adopted: &[usize],
) -> PermTriggerFlags {
    let stack_len = permanent.card_sources.len();
    let mut total = 0u32;
    let mut used = 0u32;
    let mut flags = PermTriggerFlags::default();

    for (index, source) in permanent.card_sources.iter().enumerate() {
        // Never leak hidden face-down card identities or OPTs.
        if source.face_down {
            continue;
        }
        let Some(effects) = game.registry_effects(source.card_id(&game.card_data), source.handle())
        else {
            continue;
        };
        let is_adopted = adopted.contains(&index);
        let mut source_total = 0u32;
        let mut source_used = 0u32;
        let mut seen_keys: [u8; 16] = [0; 16];
        let mut seen_len = 0usize;
        for (slot, effect) in effects.iter().enumerate() {
            if !Game::source_effect_is_active(index, stack_len, is_adopted, effect) {
                continue;
            }
            if effect.max_per_turn == 0 {
                classify_trigger_readiness(&mut flags, effect.timing);
                continue;
            }
            let base_key = effect.shared_opt_group.unwrap_or(slot as u8);
            let key = game.opt_key_for_source(
                handle,
                source.handle(),
                effect.inherited,
                effect.linked,
                base_key,
            );
            let is_exhausted = permanent.activation_count(source.handle(), key) >= effect.max_per_turn;
            if !is_exhausted {
                classify_trigger_readiness(&mut flags, effect.timing);
            }
            // Multi-timing shared OPT clauses (e.g. `[On Enter][On Digivolve][OPT]`)
            // lower into multiple `Effect` rows sharing one `shared_opt_group`; count once.
            if seen_keys[..seen_len].contains(&key) {
                continue;
            }
            if seen_len < seen_keys.len() {
                seen_keys[seen_len] = key;
                seen_len += 1;
            }
            source_total += 1;
            if is_exhausted {
                source_used += 1;
            }
        }
        total += source_total;
        used += source_used;
        if index < layout::PERM_MAX_SOURCES {
            let row = base + layout::PERM_SOURCE_START_OFFSET + index * layout::PERM_SOURCE_ENTRY_SIZE;
            t[row + layout::PERM_SOURCE_OPT_STATE_OFFSET] = if source_total == 0 {
                0.0
            } else {
                (source_total - source_used) as f32 / source_total as f32
            };
            t[row + layout::PERM_SOURCE_DP_CONTRIBUTION_OFFSET] =
                game.source_dp_from_effects(handle, index, is_adopted, &effects) as f32 / DP_NORM;
        }
    }

    // Also include OPT effects on visible linked cards.
    for linked in &permanent.linked_cards {
        if linked.face_down {
            continue;
        }
        let Some(effects) = game.registry_effects(linked.card_id(&game.card_data), linked.handle())
        else {
            continue;
        };
        let mut seen_linked_keys: [u8; 16] = [0; 16];
        let mut seen_linked_len = 0usize;
        for (slot, effect) in effects.iter().enumerate() {
            if !effect.linked {
                continue;
            }
            if effect.max_per_turn == 0 {
                classify_trigger_readiness(&mut flags, effect.timing);
                continue;
            }
            let base_key = effect.shared_opt_group.unwrap_or(slot as u8);
            let key = game.opt_key_for_source(handle, linked.handle(), false, true, base_key);
            let is_exhausted = permanent.activation_count(linked.handle(), key) >= effect.max_per_turn;
            if !is_exhausted {
                classify_trigger_readiness(&mut flags, effect.timing);
            }
            if seen_linked_keys[..seen_linked_len].contains(&key) {
                continue;
            }
            if seen_linked_len < seen_linked_keys.len() {
                seen_linked_keys[seen_linked_len] = key;
                seen_linked_len += 1;
            }
            total += 1;
            if is_exhausted {
                used += 1;
            }
        }
    }

    t[base + layout::PERM_OPT_TOTAL_OFFSET] = total as f32;
    t[base + layout::PERM_OPT_USED_OFFSET] = used as f32;
    flags
}

fn permanent_has_delay(game: &Game, permanent: &Permanent) -> bool {
    let top = permanent.top_card();
    let Some(effects) = game.registry_effects(top.card_id(&game.card_data), top.handle()) else {
        return false;
    };
    effects
        .iter()
        .any(|e| e.timing == EffectTiming::DelayEffect || e.delay_trigger.is_some())
}

fn write_own_hand(
    t: &mut [f32],
    game: &Game,
    registry: &CardRegistry,
    player_id: PlayerId,
    mask: &[f32],
) {
    let player = game.player(player_id);
    let in_counter = game.current_phase == GamePhase::CounterTiming;
    for (idx, card_source) in player.hand.iter().take(layout::OWN_HAND_ROWS).enumerate() {
        let base = layout::OFF_OWN_HAND + idx * layout::OWN_HAND_ROW_SIZE;
        t[base + layout::OWN_HAND_PRESENT_OFFSET] = 1.0;
        t[base + layout::OWN_HAND_CARD_ID_OFFSET] =
            registry.index_for_card_data(&game.card_data[card_source.data_index]) as f32;

        let can_play = mask.get(PLAY_HAND_START as usize + idx).copied().unwrap_or(0.0);
        let can_hand_eff = mask
            .get(HAND_EFFECT_START as usize + idx)
            .copied()
            .unwrap_or(0.0);
        let can_dna = mask
            .get(DNA_DIGIVOLVE_START as usize + idx)
            .copied()
            .unwrap_or(0.0);
        t[base + layout::OWN_HAND_CAN_PLAY_OFFSET] = can_play;
        t[base + layout::OWN_HAND_CAN_HAND_EFFECT_OFFSET] = can_hand_eff;
        t[base + layout::OWN_HAND_CAN_DNA_DIGIVOLVE_OFFSET] = can_dna;

        let base_cost = i32::from(card_source.play_cost(&game.card_data));
        let reduction =
            game.declarable_cost_reduction(player_id, card_source.handle(), CostReductionKind::Play);
        let eff_play_cost = (base_cost - reduction).max(0);
        t[base + layout::OWN_HAND_EFFECTIVE_PLAY_COST_OFFSET] =
            (eff_play_cost as f32 / 15.0).min(2.0);
        t[base + layout::OWN_HAND_COST_REDUCTION_DELTA_OFFSET] =
            ((base_cost - eff_play_cost) as f32 / 10.0).clamp(-1.0, 2.0);

        let digivolve_start = DIGIVOLVE_START as usize + idx * FIELDS_PER_HAND as usize;
        let can_evo_breeding = mask
            .get(digivolve_start + BREEDING_TARGET as usize)
            .copied()
            .unwrap_or(0.0)
            > 0.5;
        let mut can_evo_battle = false;
        let mut min_evo_cost: Option<i32> = None;

        for field_slot in 0..FIELDS_PER_HAND as usize {
            if mask
                .get(digivolve_start + field_slot)
                .copied()
                .unwrap_or(0.0)
                <= 0.5
            {
                continue;
            }
            let target_perm = if field_slot == BREEDING_TARGET as usize {
                player.breeding_area.as_ref()
            } else {
                can_evo_battle = true;
                player.battle_area.get(field_slot)
            };
            if let Some(perm) = target_perm {
                let est = estimate_min_evo_cost(card_source, perm, &game.card_data);
                min_evo_cost = Some(min_evo_cost.map_or(est, |cur| cur.min(est)));
            }
        }

        let can_evo_any = can_evo_breeding || can_evo_battle;
        t[base + layout::OWN_HAND_CAN_DIGIVOLVE_ANY_OFFSET] = bool_f32(can_evo_any);
        t[base + layout::OWN_HAND_CAN_DIGIVOLVE_BREEDING_OFFSET] = bool_f32(can_evo_breeding);
        t[base + layout::OWN_HAND_CAN_DIGIVOLVE_BATTLE_OFFSET] = bool_f32(can_evo_battle);
        if let Some(cost) = min_evo_cost {
            t[base + layout::OWN_HAND_MIN_DIGIVOLVE_COST_OFFSET] =
                (cost.max(0) as f32 / 10.0).min(2.0);
        }
        t[base + layout::OWN_HAND_CAN_COUNTER_OFFSET] =
            bool_f32(in_counter && (can_play > 0.5 || can_hand_eff > 0.5 || can_evo_any || can_dna > 0.5));
    }
}

fn estimate_min_evo_cost(
    hand_card: &CardSource,
    base_perm: &Permanent,
    data: &[CardData],
) -> i32 {
    let entry = &data[hand_card.data_index];
    let Some(base_level) = base_perm.level(data) else {
        return i32::from(hand_card.play_cost(data));
    };
    let base_colors = base_perm.top_card().colors(data);
    let mut best: Option<i32> = None;
    for evo in &entry.evo_costs {
        if evo.level == base_level && base_colors.iter().any(|c| (*c as u8) == evo.card_color) {
            let cost = i32::from(evo.memory_cost);
            best = Some(best.map_or(cost, |b| b.min(cost)));
        }
    }
    best.unwrap_or_else(|| {
        entry
            .evo_costs
            .iter()
            .map(|e| i32::from(e.memory_cost))
            .min()
            .unwrap_or_else(|| i32::from(hand_card.play_cost(data)))
    })
}

fn write_known_zone_cards(
    t: &mut [f32],
    game: &Game,
    registry: &CardRegistry,
    observer: PlayerId,
    opponent: PlayerId,
) {
    let mut row = 0usize;
    row = write_zone_rows(t, row, game, registry, &game.player(observer).trash, 1.0, 45);
    let _ = write_zone_rows(t, row, game, registry, &game.player(opponent).trash, -1.0, 45);
    write_security_rows(t, 90, game, registry, game.player(observer), 1.0);
    write_security_rows(t, 100, game, registry, game.player(opponent), -1.0);
    let _ = write_zone_rows(t, 110, game, registry, &game.revealed_cards, 0.0, 10);
}

fn write_zone_rows(
    t: &mut [f32],
    start_row: usize,
    game: &Game,
    registry: &CardRegistry,
    cards: &[CardSource],
    owner_rel: f32,
    limit: usize,
) -> usize {
    for (idx, card_source) in cards.iter().take(limit).enumerate() {
        let base = layout::OFF_KNOWN_ZONE_CARDS + (start_row + idx) * layout::KNOWN_ZONE_ROW_SIZE;
        t[base + layout::KNOWN_ZONE_PRESENT_OFFSET] = 1.0;
        t[base + layout::KNOWN_ZONE_CARD_ID_OFFSET] =
            registry.index_for_card_data(&game.card_data[card_source.data_index]) as f32;
        t[base + layout::KNOWN_ZONE_OWNER_OFFSET] = owner_rel;
        t[base + layout::KNOWN_ZONE_POS_NORM_OFFSET] = idx as f32 / limit.max(1) as f32;
    }
    start_row + limit
}

fn write_security_rows(
    t: &mut [f32],
    start_row: usize,
    game: &Game,
    registry: &CardRegistry,
    owner: &Player,
    owner_rel: f32,
) {
    for (idx, card_source) in owner.security.iter().take(10).enumerate() {
        let base = layout::OFF_KNOWN_ZONE_CARDS + (start_row + idx) * layout::KNOWN_ZONE_ROW_SIZE;
        t[base + layout::KNOWN_ZONE_PRESENT_OFFSET] = 1.0;
        if owner.face_up_security.contains(&card_source.card_index) {
            t[base + layout::KNOWN_ZONE_CARD_ID_OFFSET] =
                registry.index_for_card_data(&game.card_data[card_source.data_index]) as f32;
        }
        t[base + layout::KNOWN_ZONE_OWNER_OFFSET] = owner_rel;
        t[base + layout::KNOWN_ZONE_POS_NORM_OFFSET] = idx as f32 / 10.0;
    }
}

fn write_pending_choice_features(
    t: &mut [f32],
    game: &Game,
    registry: &CardRegistry,
    observer: PlayerId,
) {
    let Some(sel) = game.pending_selection.as_ref() else {
        return;
    };
    if observer != sel.selecting_player {
        return;
    }
    let source_index = game
        .card_data_for_handle(sel.source_card)
        .map(|card| registry.get_index(&card.card_id) as f32)
        .unwrap_or(0.0);
    let card_page = sel.card_choice.as_ref().map(|owner| owner.view(game, observer));
    let presented_actions: Vec<u16> = card_page
        .as_ref()
        .map(|page| page.rows.iter().map(|row| row.action_id).collect())
        .unwrap_or_else(|| sel.valid_action_ids.clone());

    for (row, action_id) in presented_actions
        .iter()
        .take(layout::PENDING_CHOICE_ROWS)
        .enumerate()
    {
        let base = layout::OFF_PENDING_CHOICE_FEATURES + row * layout::PENDING_CHOICE_ROW_SIZE;
        t[base + layout::PENDING_PRESENT_OFFSET] = 1.0;
        t[base + layout::PENDING_SELECTING_PLAYER_OFFSET] =
            relative_player(sel.selecting_player, observer);
        t[base + layout::PENDING_NORM_ACTION_ID_OFFSET] =
            *action_id as f32 / ACTION_SPACE_SIZE as f32;
        t[base + layout::PENDING_ROW_NORM_OFFSET] = row as f32 / layout::PENDING_CHOICE_ROWS as f32;
        t[base + layout::PENDING_TOTAL_ROWS_NORM_OFFSET] =
            (presented_actions.len() as f32 / layout::PENDING_CHOICE_ROWS as f32).min(1.0);
        t[base + layout::PENDING_RAW_ACTION_ID_OFFSET] = *action_id as f32;

        let choice = sel
            .effect_choices
            .as_ref()
            .and_then(|choices| choices.iter().find(|c| c.action_id == *action_id));
        t[base + layout::PENDING_IS_OPTIONAL_OFFSET] = bool_f32(
            choice
                .map(|c| c.is_optional)
                .unwrap_or(sel.is_optional),
        );
        t[base + layout::PENDING_SOURCE_CARD_ID_OFFSET] = source_index;

        if let Some(choice) = choice {
            if let Some(timing) = choice.timing {
                t[base + layout::PENDING_TIMING_START + timing_bucket(timing)] = 1.0;
            }
            if let Some(source_kind) = choice.source_kind {
                match source_kind {
                    EffectSourceKind::Digimon => t[base + layout::PENDING_SOURCE_KIND_START] = 1.0,
                    EffectSourceKind::Tamer => {
                        t[base + layout::PENDING_SOURCE_KIND_START + 1] = 1.0
                    }
                    EffectSourceKind::Option => {
                        t[base + layout::PENDING_SOURCE_KIND_START + 2] = 1.0
                    }
                    EffectSourceKind::Rule => {
                        t[base + layout::PENDING_SOURCE_KIND_START + 3] = 1.0
                    }
                    EffectSourceKind::DigimonAndTamer => {
                        t[base + layout::PENDING_SOURCE_KIND_START] = 1.0;
                        t[base + layout::PENDING_SOURCE_KIND_START + 1] = 1.0;
                    }
                    EffectSourceKind::DigiEgg => {
                        t[base + layout::PENDING_SOURCE_KIND_START + 4] = 1.0;
                    }
                }
            }
            if let Some(sc) = choice.source_card {
                t[base + layout::PENDING_SOURCE_CARD_ID_OFFSET] = game
                    .card_data_for_handle(sc)
                    .map(|card| registry.get_index(&card.card_id) as f32)
                    .unwrap_or(source_index);
            }
            write_effect_category_flags(
                t,
                base + layout::PENDING_EFFECT_CATEGORIES_START,
                choice.observation_metadata.categories,
            );
            if let Some(count) = choice.count_choice {
                match count.operation {
                    CountChoiceOperation::Commit(v) => {
                        t[base + layout::PENDING_COUNT_COMMIT_OFFSET] = 1.0;
                        t[base + layout::PENDING_COUNT_DECLARED_OFFSET] =
                            (v.declared as f32 / 10.0).min(5.0);
                        t[base + layout::PENDING_COUNT_PAYABLE_OFFSET] =
                            (v.payable as f32 / 10.0).min(5.0);
                    }
                    CountChoiceOperation::PreviousPage => {
                        t[base + layout::PENDING_COUNT_PREV_OFFSET] = 1.0;
                    }
                    CountChoiceOperation::NextPage => {
                        t[base + layout::PENDING_COUNT_NEXT_OFFSET] = 1.0;
                    }
                }
                if let Some(host) = count.host {
                    t[base + layout::PENDING_COUNT_HOST_OWNER_OFFSET] =
                        relative_player(host.player, observer);
                    t[base + layout::PENDING_COUNT_HOST_SLOT_OFFSET] =
                        host.field_index as f32 / 14.0;
                }
            }
        }

        if let Some(page) = &card_page {
            if let Some(presented) = page.rows.get(row) {
                t[base + layout::PENDING_CARD_PRESENT_OFFSET] = 1.0;
                match presented.operation {
                    CardChoiceOperation::CommitCard => {
                        t[base + layout::PENDING_CARD_COMMIT_OFFSET] = 1.0;
                    }
                    CardChoiceOperation::InspectCard => {
                        t[base + layout::PENDING_CARD_INSPECT_OFFSET] = 1.0;
                    }
                    CardChoiceOperation::PreviousPage => {
                        t[base + layout::PENDING_CARD_NAV_DECLINE_OFFSET] = -1.0;
                    }
                    CardChoiceOperation::NextPage | CardChoiceOperation::RefreshPage => {
                        t[base + layout::PENDING_CARD_NAV_DECLINE_OFFSET] = 1.0;
                    }
                    CardChoiceOperation::Decline | CardChoiceOperation::FinishImpossible => {
                        t[base + layout::PENDING_CARD_NAV_DECLINE_OFFSET] = 0.5;
                    }
                }
                t[base + layout::PENDING_CARD_ZONE_OFFSET] = match presented.zone {
                    Some(CardChoiceZone::BattleSource) => 1.0 / 6.0,
                    Some(CardChoiceZone::BreedingSource) => 2.0 / 6.0,
                    Some(CardChoiceZone::Security) => 3.0 / 6.0,
                    Some(CardChoiceZone::Hand) => 4.0 / 6.0,
                    Some(CardChoiceZone::Trash) => 5.0 / 6.0,
                    Some(CardChoiceZone::BattleTop) => 1.0,
                    None => 0.0,
                };
                if let Some(owner) = presented.owner {
                    t[base + layout::PENDING_CARD_OWNER_OFFSET] = relative_player(owner, observer);
                }
                t[base + layout::PENDING_CARD_CARRIER_SLOT_OFFSET] = presented
                    .carrier_slot
                    .map(|s| f32::from(s) / 14.0)
                    .unwrap_or(-1.0);
                if presented.identity_visible {
                    t[base + layout::PENDING_CARD_IDENTITY_VISIBLE_OFFSET] = 1.0;
                    if let Some(id) = &presented.card_id {
                        t[base + layout::PENDING_CARD_ID_OFFSET] =
                            f32::from(registry.get_index(id));
                    }
                }
            }
        }
    }
}

/// Fair-information remaining unseen card counts per unique card in observer's
/// original decklist: subtracts ONLY copies visibly located in observer's own
#[derive(Clone, Copy)]
struct DecklistRow<'a> {
    card_id: &'a str,
    reg_idx: u16,
    orig_count: u16,
    visible: u32,
    in_hand: u32,
    in_trash: u32,
}

#[inline]
fn bump_deck_row(
    rows: &mut [DecklistRow<'_>],
    card: &CardData,
    registry: &CardRegistry,
    hand: bool,
    trash: bool,
) {
    let reg_idx = registry.index_for_card_data(card);
    let cid = card.card_id.as_str();
    if reg_idx != 0 {
        if let Ok(idx) = rows.binary_search_by(|r| {
            r.reg_idx.cmp(&reg_idx).then_with(|| r.card_id.cmp(cid))
        }) {
            let row = &mut rows[idx];
            row.visible += 1;
            if hand {
                row.in_hand += 1;
            }
            if trash {
                row.in_trash += 1;
            }
            return;
        }
        return;
    }
    for row in rows.iter_mut() {
        if row.card_id == cid {
            row.visible += 1;
            if hand {
                row.in_hand += 1;
            }
            if trash {
                row.in_trash += 1;
            }
            return;
        }
    }
}

fn fill_decklist_rows(
    t: &mut [f32],
    game: &Game,
    player: &Player,
    player_id: PlayerId,
    registry: &CardRegistry,
    rows: &mut [DecklistRow<'_>],
) {
    for card in &player.hand {
        bump_deck_row(rows, &game.card_data[card.data_index], registry, true, false);
    }
    for card in &player.trash {
        bump_deck_row(rows, &game.card_data[card.data_index], registry, false, true);
    }
    for perm in &player.battle_area {
        count_visible_perm_cards(perm, &game.card_data, registry, rows);
    }
    if let Some(perm) = player.breeding_area.as_ref() {
        count_visible_perm_cards(perm, &game.card_data, registry, rows);
    }
    if !player.face_up_security.is_empty() {
        for card in &player.security {
            if player.face_up_security.contains(&card.card_index) {
                bump_deck_row(rows, &game.card_data[card.data_index], registry, false, false);
            }
        }
    }
    for card in &game.revealed_cards {
        if card.owner == player_id {
            bump_deck_row(rows, &game.card_data[card.data_index], registry, false, false);
        }
    }

    for (row_index, row) in rows.iter().take(layout::DECKLIST_ROWS).enumerate() {
        let base = layout::OFF_OWN_ORIGINAL_DECKLIST + row_index * layout::DECKLIST_ROW_SIZE;
        let rem = (row.orig_count as u32).saturating_sub(row.visible);

        t[base + layout::DECKLIST_PRESENT_OFFSET] = 1.0;
        t[base + layout::DECKLIST_CARD_ID_OFFSET] = row.reg_idx as f32;
        t[base + layout::DECKLIST_ORIGINAL_COUNT_OFFSET] = row.orig_count as f32 / 4.0;
        t[base + layout::DECKLIST_REMAINING_UNSEEN_OFFSET] = rem as f32 / 4.0;
        t[base + layout::DECKLIST_IN_HAND_OFFSET] = row.in_hand as f32 / 4.0;
        t[base + layout::DECKLIST_IN_TRASH_OFFSET] = row.in_trash as f32 / 4.0;
    }
}

/// hand, own trash, own non-facedown battle/breeding stacks & linked cards,
/// own face-up security, and observer-owned revealed cards.
fn write_own_original_decklist(
    t: &mut [f32],
    game: &Game,
    player_id: PlayerId,
    registry: &CardRegistry,
) {
    let player = game.player(player_id);
    let n = player.original_deck.len();
    if n == 0 {
        return;
    }
    // Zero-allocation fast path for all legal Digimon decks (<= 55 unique card IDs).
    if n <= layout::DECKLIST_ROWS {
        let mut stack_rows = [DecklistRow {
            card_id: "",
            reg_idx: 0,
            orig_count: 0,
            visible: 0,
            in_hand: 0,
            in_trash: 0,
        }; layout::DECKLIST_ROWS];
        for (dst, entry) in stack_rows.iter_mut().zip(player.original_deck.iter()) {
            dst.card_id = entry.card_id.as_str();
            dst.reg_idx = registry.get_index(&entry.card_id);
            dst.orig_count = entry.count;
        }
        let active = &mut stack_rows[..n];
        active.sort_unstable_by(|a, b| a.reg_idx.cmp(&b.reg_idx).then_with(|| a.card_id.cmp(b.card_id)));
        fill_decklist_rows(t, game, player, player_id, registry, active);
        return;
    }

    let mut heap_rows: Vec<DecklistRow<'_>> = player
        .original_deck
        .iter()
        .map(|entry| DecklistRow {
            card_id: entry.card_id.as_str(),
            reg_idx: registry.get_index(&entry.card_id),
            orig_count: entry.count,
            visible: 0,
            in_hand: 0,
            in_trash: 0,
        })
        .collect();
    heap_rows.sort_unstable_by(|a, b| a.reg_idx.cmp(&b.reg_idx).then_with(|| a.card_id.cmp(b.card_id)));
    heap_rows.truncate(layout::DECKLIST_ROWS);
    fill_decklist_rows(t, game, player, player_id, registry, &mut heap_rows);
}

fn count_visible_perm_cards(
    perm: &Permanent,
    card_data: &[CardData],
    registry: &CardRegistry,
    rows: &mut [DecklistRow<'_>],
) {
    for src in &perm.card_sources {
        if !src.face_down {
            bump_deck_row(rows, &card_data[src.data_index], registry, false, false);
        }
    }
    for linked in &perm.linked_cards {
        if !linked.face_down {
            bump_deck_row(rows, &card_data[linked.data_index], registry, false, false);
        }
    }
}

fn can_attack_from_slot(action_mask: &[f32], slot: usize) -> f32 {
    if slot >= MAX_FIELD_SLOTS as usize {
        return 0.0;
    }
    let start = ATTACK_START as usize + slot * TARGETS_PER_ATTACKER as usize;
    let end = start + TARGETS_PER_ATTACKER as usize;
    bool_f32((start..end).any(|a| action_mask.get(a).copied().unwrap_or(0.0) > 0.5))
}

fn timing_bucket(timing: EffectTiming) -> usize {
    use EffectTiming::*;
    match timing {
        OnPlay => 0,
        WhenDigivolving | OnDigivolve | OnDnaDigivolve => 1,
        OnAttack | WhenAttacking => 2,
        SecuritySkill | OnSecurityCheck | OnLoseSecurity | OnDiscardSecurity => 3,
        EndOfYourTurn | EndOfOpponentsTurn => 4,
        StartOfYourTurn
        | StartOfOpponentsTurn
        | StartOfYourMainPhase
        | StartOfOpponentsMainPhase => 5,
        OnDeletion | OnAnyDeletion => 6,
        CounterEffect => 7,
        OptionMain | DelayEffect => 8,
        _ => 11,
    }
}

fn write_effect_category_flags(
    t: &mut [f32],
    start: usize,
    flags: crate::effect::EffectCategoryFlags,
) {
    t[start] = flags.delete as u8 as f32;
    t[start + 1] = flags.suspend as u8 as f32;
    t[start + 2] = flags.unsuspend as u8 as f32;
    t[start + 3] = flags.bounce as u8 as f32;
    t[start + 4] = flags.bottom_deck as u8 as f32;
    t[start + 5] = flags.dp_change as u8 as f32;
    t[start + 6] = flags.draw_search as u8 as f32;
    t[start + 7] = flags.memory as u8 as f32;
    t[start + 8] = flags.play as u8 as f32;
    t[start + 9] = flags.digivolve as u8 as f32;
    t[start + 10] = flags.recover as u8 as f32;
    t[start + 11] = flags.trash_security as u8 as f32;
    t[start + 12] = flags.grant_keyword as u8 as f32;
    t[start + 13] = flags.grant_immunity as u8 as f32;
    t[start + 14] = flags.protection as u8 as f32;
}

fn permanent_base(player_row: usize, slot: usize) -> usize {
    layout::OFF_PERMANENT_SLOTS
        + (player_row * layout::PERMANENT_SLOTS_PER_PLAYER + slot) * layout::PERMANENT_SLOT_SIZE
}

#[inline]
fn relative_player(player: PlayerId, observer: PlayerId) -> f32 {
    if player == observer {
        1.0
    } else {
        -1.0
    }
}

#[inline]
fn bool_f32(v: bool) -> f32 {
    if v {
        1.0
    } else {
        0.0
    }
}
