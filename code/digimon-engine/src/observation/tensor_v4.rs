//! Entity-native, combo- & trigger-aware `standard_v4` observation tensor builder
//! (`6,450` floats).
//!
//! Strictly read-only projection of `&Game`. Preserves every collision-free
//! `standard_v3` feature (by projecting the v3 base blocks into their v4 offsets)
//! and layers on the v4 tactical, trigger-queue, armed-OPT, discount-chain, and
//! pending-choice ↔ host-permanent cross-link signals.

use crate::action::space::{BREEDING_TARGET, DIGIVOLVE_START, FIELDS_PER_HAND, PASS};
use crate::card_data::CardData;
use crate::card_registry::CardRegistry;
use crate::card_source::CardSource;
use crate::count_choice::CountChoiceOperation;
use crate::enums::{CardKind, EffectTiming, ModifierType, PlayerId};
use crate::game::Game;
use crate::game_actions::CostReductionKind;
use crate::observation::tensor_v3::{self, PermTriggerFlags};
use crate::owned_card_choice::CardChoiceOperation;
use crate::permanent::PermanentHandle;
use crate::selection::AttackTarget;
use crate::tensor_profiles::standard::v3 as layout_v3;
use crate::tensor_profiles::standard::v4 as layout;

pub fn build_tensor_standard_v4(
    game: &Game,
    player_id: PlayerId,
    registry: &CardRegistry,
) -> Vec<f32> {
    let mask = crate::action::build_action_mask(game, player_id);
    build_tensor_standard_v4_with_mask(game, player_id, registry, &mask)
}

pub(crate) fn build_tensor_standard_v4_with_mask(
    game: &Game,
    player_id: PlayerId,
    registry: &CardRegistry,
    mask: &[f32],
) -> Vec<f32> {
    let (v3, readiness) =
        tensor_v3::build_tensor_standard_v3_with_readiness(game, player_id, registry, mask);
    let mut t = vec![0.0f32; layout::TENSOR_SIZE];
    let opponent_id = game.next_clockwise(player_id);

    // 1) Copy shared v3 sections into their v4 offsets.
    t[layout::OFF_GLOBAL_FEATURES..layout::OFF_GLOBAL_FEATURES + layout_v3::GLOBAL_FEATURES_SIZE]
        .copy_from_slice(
            &v3[layout_v3::OFF_GLOBAL_FEATURES
                ..layout_v3::OFF_GLOBAL_FEATURES + layout_v3::GLOBAL_FEATURES_SIZE],
        );
    t[layout::OFF_GLOBAL_FEATURES + layout::GLOBAL_TENSOR_VERSION_OFFSET] =
        layout::TENSOR_VERSION as f32;

    t[layout::OFF_PLAYER_SUMMARY..layout::OFF_PLAYER_SUMMARY + layout::PLAYER_SUMMARY_SIZE]
        .copy_from_slice(
            &v3[layout_v3::OFF_PLAYER_SUMMARY
                ..layout_v3::OFF_PLAYER_SUMMARY + layout_v3::PLAYER_SUMMARY_SIZE],
        );

    t[layout::OFF_ACTIVE_LINGERING_EFFECTS
        ..layout::OFF_ACTIVE_LINGERING_EFFECTS + layout::LINGERING_EFFECTS_SIZE]
        .copy_from_slice(
            &v3[layout_v3::OFF_ACTIVE_LINGERING_EFFECTS
                ..layout_v3::OFF_ACTIVE_LINGERING_EFFECTS + layout_v3::LINGERING_EFFECTS_SIZE],
        );

    for row in 0..layout::PERMANENT_ROW_COUNT {
        let src_base = layout_v3::OFF_PERMANENT_SLOTS + row * layout_v3::PERMANENT_SLOT_SIZE;
        let dst_base = layout::OFF_PERMANENT_SLOTS + row * layout::PERMANENT_SLOT_SIZE;
        // Header (0..56)
        t[dst_base..dst_base + layout_v3::PERM_SOURCE_START_OFFSET].copy_from_slice(
            &v3[src_base..src_base + layout_v3::PERM_SOURCE_START_OFFSET],
        );
        // Sources (12 x 3 = 36 floats) shifted from offset 56 -> 64
        let src_sources_len = layout::PERM_MAX_SOURCES * layout::PERM_SOURCE_ENTRY_SIZE;
        t[dst_base + layout::PERM_SOURCE_START_OFFSET
            ..dst_base + layout::PERM_SOURCE_START_OFFSET + src_sources_len]
            .copy_from_slice(
                &v3[src_base + layout_v3::PERM_SOURCE_START_OFFSET
                    ..src_base + layout_v3::PERM_SOURCE_START_OFFSET + src_sources_len],
            );
    }

    for row in 0..layout::OWN_HAND_ROWS {
        let src_base = layout_v3::OFF_OWN_HAND + row * layout_v3::OWN_HAND_ROW_SIZE;
        let dst_base = layout::OFF_OWN_HAND + row * layout::OWN_HAND_ROW_SIZE;
        t[dst_base..dst_base + layout_v3::OWN_HAND_ROW_SIZE]
            .copy_from_slice(&v3[src_base..src_base + layout_v3::OWN_HAND_ROW_SIZE]);
    }

    t[layout::OFF_KNOWN_ZONE_CARDS..layout::OFF_KNOWN_ZONE_CARDS + layout::KNOWN_ZONE_SIZE]
        .copy_from_slice(
            &v3[layout_v3::OFF_KNOWN_ZONE_CARDS
                ..layout_v3::OFF_KNOWN_ZONE_CARDS + layout_v3::KNOWN_ZONE_SIZE],
        );

    for row in 0..layout::PENDING_CHOICE_ROWS {
        let src_base =
            layout_v3::OFF_PENDING_CHOICE_FEATURES + row * layout_v3::PENDING_CHOICE_ROW_SIZE;
        let dst_base = layout::OFF_PENDING_CHOICE_FEATURES + row * layout::PENDING_CHOICE_ROW_SIZE;
        t[dst_base..dst_base + layout_v3::PENDING_CHOICE_ROW_SIZE]
            .copy_from_slice(&v3[src_base..src_base + layout_v3::PENDING_CHOICE_ROW_SIZE]);
    }

    t[layout::OFF_OWN_ORIGINAL_DECKLIST
        ..layout::OFF_OWN_ORIGINAL_DECKLIST + layout::DECKLIST_SIZE]
        .copy_from_slice(
            &v3[layout_v3::OFF_OWN_ORIGINAL_DECKLIST
                ..layout_v3::OFF_OWN_ORIGINAL_DECKLIST + layout_v3::DECKLIST_SIZE],
        );

    // 2) Populate v4-exclusive sections & fields.
    write_queued_effects(&mut t, game, registry, player_id);

    let own_summary =
        write_v4_permanent_extras(&mut t, &readiness, game, player_id, 0, player_id, mask);
    let _opp_summary =
        write_v4_permanent_extras(&mut t, &readiness, game, player_id, 1, opponent_id, &[]);

    let hand_has_chain = write_v4_hand_extras(&mut t, game, player_id, mask);
    write_v4_pending_extras(&mut t, game, registry, player_id);
    write_v4_global_extras(&mut t, game, player_id, opponent_id, own_summary, hand_has_chain);

    t
}

#[derive(Default, Clone, Copy)]
struct SideReadinessSummary {
    armed_sec_loss_reaction: bool,
    armed_tamer_trash_reaction: bool,
    armed_cost_reduction_count: u32,
}

fn write_queued_effects(t: &mut [f32], game: &Game, registry: &CardRegistry, observer: PlayerId) {
    for (idx, qe) in game
        .effect_queue
        .iter()
        .take(layout::QUEUED_EFFECT_ROWS)
        .enumerate()
    {
        let base = layout::OFF_QUEUED_EFFECTS + idx * layout::QUEUED_EFFECT_ROW_SIZE;
        t[base + layout::QUEUED_PRESENT_OFFSET] = 1.0;
        let src_idx = if !qe.card_id.is_empty() {
            registry.get_index(&qe.card_id) as f32
        } else {
            game.card_data_for_handle(qe.source_card)
                .map(|c| registry.index_for_card_data(c) as f32)
                .unwrap_or(0.0)
        };
        t[base + layout::QUEUED_SOURCE_CARD_ID_OFFSET] = src_idx;
        if let Some(host_h) = qe.source_permanent {
            if let Some(perm) = game.player(host_h.player).battle_area.get(host_h.index as usize) {
                t[base + layout::QUEUED_HOST_TOP_CARD_ID_OFFSET] =
                    registry.index_for_card_data(&game.card_data[perm.top_card().data_index])
                        as f32;
            }
        }
        t[base + layout::QUEUED_CONTROLLER_OFFSET] = relative_player(qe.controller, observer);
        t[base + layout::QUEUED_IS_OPTIONAL_OFFSET] = bool_f32(qe.is_optional);
        t[base + layout::QUEUED_IS_TURN_PLAYER_OFFSET] = bool_f32(qe.is_turn_player);
        t[base + layout::QUEUED_TIMING_BUCKET_NORM_OFFSET] =
            timing_bucket(qe.timing) as f32 / 11.0;
        t[base + layout::QUEUED_POS_NORM_OFFSET] = idx as f32 / layout::QUEUED_EFFECT_ROWS as f32;
    }
}

#[allow(clippy::too_many_arguments)]
fn write_v4_permanent_extras(
    t: &mut [f32],
    readiness: &[PermTriggerFlags; layout::PERMANENT_ROW_COUNT],
    game: &Game,
    observer: PlayerId,
    player_row: usize,
    player_id: PlayerId,
    action_mask: &[f32],
) -> SideReadinessSummary {
    let mut summary = SideReadinessSummary::default();
    let player = game.player(player_id);
    let pending_host = game
        .pending_selection
        .as_ref()
        .and_then(|s| s.source_permanent);

    for (slot, permanent) in player.battle_area.iter().take(14).enumerate() {
        let handle = PermanentHandle {
            player: player_id,
            index: slot as u8,
        };
        let row_idx = player_row * layout::PERMANENT_SLOTS_PER_PLAYER + slot;
        let base = permanent_base(player_row, slot);
        let is_pending_host = pending_host == Some(handle);
        let has_queued = game
            .effect_queue
            .iter()
            .any(|qe| qe.source_permanent == Some(handle));

        let flags = readiness[row_idx];

        let top_data = &game.card_data[permanent.top_card().data_index];
        let facedown_count = permanent.card_sources.iter().filter(|s| s.face_down).count();
        let tamer_fuel_armed =
            top_data.card_kind == CardKind::Tamer && !permanent.is_suspended && facedown_count > 0;

        let has_hand_evo_followup = if player_id == observer && !action_mask.is_empty() {
            slot_has_legal_hand_evo(action_mask, slot)
        } else {
            false
        };

        t[base + layout::PERM_IS_PENDING_SOURCE_HOST_OFFSET] = bool_f32(is_pending_host);
        t[base + layout::PERM_HAS_QUEUED_EFFECT_OFFSET] = bool_f32(has_queued);
        t[base + layout::PERM_OPT_WHEN_ATTACKING_READY_OFFSET] =
            bool_f32(flags.when_attacking_ready);
        t[base + layout::PERM_OPT_REACTIVE_READY_OFFSET] = bool_f32(flags.reactive_ready);
        t[base + layout::PERM_OPT_COST_REDUCTION_READY_OFFSET] =
            bool_f32(flags.cost_reduction_ready);
        t[base + layout::PERM_OPT_END_OR_START_READY_OFFSET] =
            bool_f32(flags.end_or_start_ready);
        t[base + layout::PERM_TAMER_FUEL_ARMED_OFFSET] = bool_f32(tamer_fuel_armed);
        t[base + layout::PERM_HAS_HAND_EVO_FOLLOWUP_OFFSET] = bool_f32(has_hand_evo_followup);

        if flags.sec_loss_reaction_ready {
            summary.armed_sec_loss_reaction = true;
        }
        if flags.tamer_trash_reaction_ready || tamer_fuel_armed {
            summary.armed_tamer_trash_reaction = true;
        }
        if flags.cost_reduction_ready {
            summary.armed_cost_reduction_count += 1;
        }
    }

    if let Some(_breeding) = player.breeding_area.as_ref() {
        let base = permanent_base(player_row, 14);
        if player_id == observer && !action_mask.is_empty() {
            t[base + layout::PERM_HAS_HAND_EVO_FOLLOWUP_OFFSET] =
                bool_f32(slot_has_legal_hand_evo(action_mask, BREEDING_TARGET as usize));
        }
    }

    summary
}

fn slot_has_legal_hand_evo(mask: &[f32], field_slot: usize) -> bool {
    for hand_idx in 0..layout::OWN_HAND_ROWS {
        let idx = DIGIVOLVE_START as usize + hand_idx * FIELDS_PER_HAND as usize + field_slot;
        if mask.get(idx).copied().unwrap_or(0.0) > 0.5 {
            return true;
        }
    }
    false
}

fn write_v4_hand_extras(
    t: &mut [f32],
    game: &Game,
    player_id: PlayerId,
    mask: &[f32],
) -> bool {
    let player = game.player(player_id);
    let hand_slice = &player.hand[..player.hand.len().min(layout::OWN_HAND_ROWS)];

    // Track which hand indices can currently legally digivolve onto battle/breeding.
    let mut direct_evo_flags = [false; layout::OWN_HAND_ROWS];
    let mut hand_levels = [0u8; layout::OWN_HAND_ROWS];
    for (idx, card_source) in hand_slice.iter().enumerate() {
        let base = layout::OFF_OWN_HAND + idx * layout::OWN_HAND_ROW_SIZE;
        direct_evo_flags[idx] = t[base + layout::OWN_HAND_CAN_DIGIVOLVE_ANY_OFFSET] > 0.5;
        let data = &game.card_data[card_source.data_index];
        if data.card_kind == CardKind::Digimon {
            hand_levels[idx] = data.level.unwrap_or(0);
        }
    }

    let mut any_chain = false;
    for (idx, card_source) in hand_slice.iter().enumerate() {
        let base = layout::OFF_OWN_HAND + idx * layout::OWN_HAND_ROW_SIZE;
        let static_min_evo = t[base + layout::OWN_HAND_MIN_DIGIVOLVE_COST_OFFSET] * 10.0;
        let can_evo_any = direct_evo_flags[idx];
        if can_evo_any {
            let evo_red = game.declarable_cost_reduction(
                player_id,
                card_source.handle(),
                CostReductionKind::Digivolve,
            ) as f32;
            let eff_evo = (static_min_evo - evo_red).max(0.0);
            t[base + layout::OWN_HAND_EFFECTIVE_MIN_EVO_COST_OFFSET] = (eff_evo / 10.0).min(2.0);
            t[base + layout::OWN_HAND_EVO_DISCOUNT_DELTA_OFFSET] =
                ((static_min_evo - eff_evo) / 5.0).clamp(0.0, 2.0);
        }

        let lvl = hand_levels[idx];
        if lvl >= 3 && lvl < 7 {
            let next_lvl = lvl + 1;
            let has_next = hand_slice.iter().enumerate().any(|(j, next_card)| {
                j != idx
                    && hand_levels[j] == next_lvl
                    && can_card_evo_from_card(next_card, card_source, &game.card_data)
            });
            t[base + layout::OWN_HAND_HAS_NEXT_LEVEL_IN_HAND_OFFSET] = bool_f32(has_next);
            if can_evo_any && has_next {
                any_chain = true;
            }
        }
        if lvl >= 4 {
            let prev_lvl = lvl - 1;
            let reachable_via_chain = hand_slice.iter().enumerate().any(|(j, prev_card)| {
                j != idx
                    && direct_evo_flags[j]
                    && hand_levels[j] == prev_lvl
                    && can_card_evo_from_card(card_source, prev_card, &game.card_data)
            });
            t[base + layout::OWN_HAND_CAN_CHAIN_EVO_THIS_TURN_OFFSET] =
                bool_f32(reachable_via_chain);
            if reachable_via_chain {
                any_chain = true;
            }
        }
    }

    // Silence unused-param warning if mask is only read via v3 copy.
    let _ = mask;
    any_chain
}

/// Fast approximate check whether `upper` has a printed evo circle matching
/// `lower`'s level and color (or shares a trait for alt-evo chains).
fn can_card_evo_from_card(upper: &CardSource, lower: &CardSource, data: &[CardData]) -> bool {
    let u = &data[upper.data_index];
    let l = &data[lower.data_index];
    let Some(lower_lvl) = l.level else {
        return false;
    };
    if u.evo_costs
        .iter()
        .any(|e| e.level == lower_lvl && l.colors.iter().any(|c| (*c as u8) == e.card_color))
    {
        return true;
    }
    // Alt-evo paths often share an archetype trait (e.g. DATA SQUAD / TS / Iliad).
    u.level == Some(lower_lvl + 1) && u.traits.iter().any(|tr| l.traits.contains(tr))
}

fn write_v4_pending_extras(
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
    let card_page = sel.card_choice.as_ref().map(|owner| owner.view(game, observer));
    let presented_actions: Vec<u16> = card_page
        .as_ref()
        .map(|page| page.rows.iter().map(|row| row.action_id).collect())
        .unwrap_or_else(|| sel.valid_action_ids.clone());

    let (host_owner_rel, host_top_card_id) = sel
        .source_permanent
        .and_then(|host_h| {
            let perm = game
                .player(host_h.player)
                .battle_area
                .get(host_h.index as usize)?;
            let top_id =
                registry.index_for_card_data(&game.card_data[perm.top_card().data_index]) as f32;
            Some((relative_player(host_h.player, observer), top_id))
        })
        .unwrap_or((0.0, 0.0));

    for (row, action_id) in presented_actions
        .iter()
        .take(layout::PENDING_CHOICE_ROWS)
        .enumerate()
    {
        let base = layout::OFF_PENDING_CHOICE_FEATURES + row * layout::PENDING_CHOICE_ROW_SIZE;
        let page_row = card_page.as_ref().and_then(|p| p.rows.get(row));
        let eff_choice = sel
            .effect_choices
            .as_ref()
            .and_then(|choices| choices.iter().find(|c| c.action_id == *action_id));

        let is_decline = *action_id == PASS
            || page_row.is_some_and(|r| {
                matches!(
                    r.operation,
                    CardChoiceOperation::Decline | CardChoiceOperation::FinishImpossible
                )
            });
        let is_nav_or_inspect = page_row.is_some_and(|r| {
            matches!(
                r.operation,
                CardChoiceOperation::InspectCard
                    | CardChoiceOperation::PreviousPage
                    | CardChoiceOperation::NextPage
                    | CardChoiceOperation::RefreshPage
            )
        }) || eff_choice.is_some_and(|c| {
            c.count_choice.is_some_and(|cc| {
                matches!(
                    cc.operation,
                    CountChoiceOperation::PreviousPage | CountChoiceOperation::NextPage
                )
            })
        });
        let is_accept_or_commit = !is_decline && !is_nav_or_inspect;

        t[base + layout::PENDING_IS_ACCEPT_OR_COMMIT_OFFSET] = bool_f32(is_accept_or_commit);
        t[base + layout::PENDING_IS_DECLINE_OFFSET] = bool_f32(is_decline);
        t[base + layout::PENDING_SOURCE_HOST_OWNER_OFFSET] = host_owner_rel;
        t[base + layout::PENDING_SOURCE_HOST_TOP_CARD_ID_OFFSET] = host_top_card_id;
    }
}

fn write_v4_global_extras(
    t: &mut [f32],
    game: &Game,
    observer: PlayerId,
    opponent: PlayerId,
    own_summary: SideReadinessSummary,
    hand_has_chain: bool,
) {
    let base = layout::OFF_GLOBAL_FEATURES;
    t[base + layout::GLOBAL_EFFECT_QUEUE_LEN_OFFSET] =
        (game.effect_queue.len() as f32 / layout::QUEUED_EFFECT_ROWS as f32).min(1.0);

    let opp = game.player(opponent);
    let mut opp_has_blocker = false;
    let mut opp_has_ace_target = false;
    for slot in 0..opp.battle_area.len().min(14) {
        let pbase = permanent_base(1, slot);
        let has_blocker = t[pbase + layout::PERM_KW_BLOCKER_OFFSET] > 0.5;
        let suspended = t[pbase + layout::PERM_SUSPENDED_OFFSET] > 0.5;
        let cannot_block = t[pbase + layout::PERM_MOD_CANNOT_BLOCK_OFFSET] > 0.5;
        if has_blocker && !suspended && !cannot_block {
            opp_has_blocker = true;
        }
        if !opp.hand.is_empty() && t[pbase + layout::PERM_IS_DIGIMON_NOW_OFFSET] > 0.5 {
            let eff_lvl = (t[pbase + layout::PERM_EFFECTIVE_LEVEL_OFFSET] * 7.0).round() as u8;
            if (4..=5).contains(&eff_lvl) {
                opp_has_ace_target = true;
            }
        }
    }

    t[base + layout::GLOBAL_OPP_HAS_LEGAL_BLOCKER_OFFSET] = bool_f32(opp_has_blocker);
    t[base + layout::GLOBAL_OPP_HAS_ACE_CANDIDATE_OFFSET] = bool_f32(opp_has_ace_target);

    if let Some(atk) = game.pending_attack.as_ref() {
        if atk.attacker.player == observer {
            if let AttackTarget::Player(def_pid) = atk.effective_target {
                let def_sec = game.player(def_pid).security.len() as i32;
                let sa_delta = game.security_attack_keyword_bonus(atk.attacker)
                    + game.dynamic_security_attack_aura_bonus(atk.attacker).unwrap_or(0)
                    + game
                        .modifiers
                        .sum(atk.attacker, ModifierType::SecurityAttackChange);
                let checks = (1 + sa_delta).max(0);
                // Direct lethal if opponent already has 0 security (or attacker's
                // check count alone exceeds remaining security when unblocked).
                let direct_lethal = def_sec == 0 || checks > def_sec;
                t[base + layout::GLOBAL_ATTACKER_IS_DIRECT_LETHAL_OFFSET] =
                    bool_f32(direct_lethal);
            }
        }
    }

    t[base + layout::GLOBAL_OWN_ARMED_SEC_LOSS_REACTION_OFFSET] =
        bool_f32(own_summary.armed_sec_loss_reaction);
    t[base + layout::GLOBAL_OWN_ARMED_TAMER_TRASH_REACTION_OFFSET] =
        bool_f32(own_summary.armed_tamer_trash_reaction);
    t[base + layout::GLOBAL_OWN_ARMED_COST_REDUCTION_COUNT_OFFSET] =
        (own_summary.armed_cost_reduction_count as f32 / 4.0).min(1.0);
    t[base + layout::GLOBAL_OWN_HAND_HAS_EVO_CHAIN_OFFSET] = bool_f32(hand_has_chain);
}

fn timing_bucket(timing: EffectTiming) -> usize {
    use EffectTiming::*;
    match timing {
        OnPlay => 0,
        WhenDigivolving | OnDigivolve | OnDnaDigivolve => 1,
        OnAttack | WhenAttacking | OnAllyAttack => 2,
        SecuritySkill
        | OnSecurityCheck
        | OnLoseSecurity
        | OnOwnSecurityRemoved
        | OnOpponentSecurityRemoved
        | OnDiscardSecurity => 3,
        EndOfYourTurn | EndOfOpponentsTurn => 4,
        StartOfYourTurn
        | StartOfOpponentsTurn
        | StartOfYourMainPhase
        | StartOfOpponentsMainPhase => 5,
        OnDeletion | OnAnyDeletion => 6,
        CounterEffect => 7,
        OptionMain | DelayEffect => 8,
        OnDigivolutionCardTrashed | OnTopCardTrashed => 9,
        BeforePayCost | BeforePayCostObserve => 10,
        _ => 11,
    }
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
