//! `standard_v3` collision-free, deck-aware observation tensor builder.
//!
//! Strictly read-only projection of `&Game` that closes the single-frame
//! observability gaps found by `puzzle-lab fuzz-tensor` (`delay_armed`,
//! `placed_this_turn`, `effective_dp`, 16 active modifier & keyword flags,
//! multi-hot `DigimonAndTamer` source kind, per-hand cost/evo affordances, and
//! fair-information remaining unseen deck counts).

use std::collections::HashMap;

use crate::action::space::{
    BREEDING_TARGET, DIGIVOLVE_START, EFFECTS_PER_PERMANENT, FIELDS_PER_HAND,
    FIELD_EFFECT_SLOT_FOR_LINK, FIELD_EFFECT_SLOT_FOR_MAIN, FIELD_EFFECT_START, HATCH,
    MOVE_FROM_BREEDING, PASS,
};
use crate::card_data::CardData;
use crate::card_registry::CardRegistry;
use crate::card_source::CardSource;
use crate::enums::{EffectSourceKind, EffectTiming, Keyword, ModifierType, PlayerId};
use crate::game::Game;
use crate::game_actions::CostReductionKind;
use crate::permanent::{Permanent, PermanentHandle};
use crate::tensor::DP_NORM;
use crate::tensor_profiles::standard::{v2_lite, v2_lite_deck, v3 as layout};
use crate::tensor_v2_lite_deck::build_tensor_standard_lite_deck_v2_with_mask;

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
    let base_v2 = build_tensor_standard_lite_deck_v2_with_mask(game, player_id, registry, mask);
    let mut tensor = vec![0.0f32; layout::TENSOR_SIZE];
    tensor[..v2_lite_deck::OFF_RESERVED]
        .copy_from_slice(&base_v2[..v2_lite_deck::OFF_RESERVED]);

    let opponent_id = game.next_clockwise(player_id);

    write_v3_global_features(&mut tensor, game, mask);
    write_v3_permanent_table(&mut tensor, game, 0, player_id, mask);
    write_v3_permanent_table(&mut tensor, game, 1, opponent_id, &[]);
    write_v3_own_hand(&mut tensor, game, player_id, mask);
    write_v3_pending_choice_extras(&mut tensor, game, player_id);
    write_v3_decklist_remaining(&mut tensor, game, player_id, registry);

    tensor
}

fn write_v3_global_features(t: &mut [f32], game: &Game, mask: &[f32]) {
    let base = layout::OFF_GLOBAL_FEATURES;
    t[base] = layout::TENSOR_VERSION as f32;
    t[base + layout::GLOBAL_CAN_HATCH_OFFSET] = mask.get(HATCH as usize).copied().unwrap_or(0.0);
    t[base + layout::GLOBAL_CAN_MOVE_FROM_BREEDING_OFFSET] =
        mask.get(MOVE_FROM_BREEDING as usize).copied().unwrap_or(0.0);
    t[base + layout::GLOBAL_CAN_PASS_OFFSET] = mask.get(PASS as usize).copied().unwrap_or(0.0);
    let legal_count = mask.iter().filter(|&&m| m > 0.5).count();
    t[base + layout::GLOBAL_LEGAL_ACTION_COUNT_OFFSET] = (legal_count as f32 / 64.0).min(1.0);
    t[base + layout::GLOBAL_IS_TURN_1_OFFSET] = if game.turn_count <= 1 { 1.0 } else { 0.0 };
}

fn write_v3_permanent_table(
    t: &mut [f32],
    game: &Game,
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
        write_v3_permanent_row(
            t,
            permanent_base(player_row, slot),
            game,
            action_mask,
            slot,
            permanent,
            Some(handle),
            false,
        );
    }
    if let Some(permanent) = player.breeding_area.as_ref() {
        write_v3_permanent_row(
            t,
            permanent_base(player_row, 14),
            game,
            action_mask,
            14,
            permanent,
            None,
            true,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn write_v3_permanent_row(
    t: &mut [f32],
    base: usize,
    game: &Game,
    action_mask: &[f32],
    slot: usize,
    permanent: &Permanent,
    handle: Option<PermanentHandle>,
    is_breeding: bool,
) {
    let age = game.turn_count.saturating_sub(permanent.turn_played);
    let placed_this_turn = permanent.turn_played == game.turn_count;
    t[base + layout::PERM_TURN_PLAYED_DELTA_OFFSET] = (age.min(5) as f32) / 5.0;
    t[base + layout::PERM_PLACED_THIS_TURN_OFFSET] = if placed_this_turn { 1.0 } else { 0.0 };

    // Delay armed: true for any battle-area permanent with a Delay effect whose
    // placing turn has passed (`turn_played < turn_count`), covering both
    // `[Main]` Delays and triggered `<Delay>` cards (for both players).
    let has_delay = !is_breeding && permanent_has_delay(game, permanent);
    let delay_armed = has_delay && permanent.turn_played < game.turn_count;
    t[base + layout::PERM_DELAY_ARMED_OFFSET] = if delay_armed { 1.0 } else { 0.0 };

    let base_dp = permanent.base_dp(&game.card_data).unwrap_or(0);
    let eff_dp = handle
        .and_then(|h| game.effective_dp(h))
        .unwrap_or(base_dp);
    t[base + layout::PERM_EFFECTIVE_DP_OFFSET] = eff_dp as f32 / DP_NORM;
    t[base + layout::PERM_DP_MODIFIER_DELTA_OFFSET] = (eff_dp - base_dp) as f32 / DP_NORM;

    let has_facedown = permanent.card_sources.iter().any(|s| s.face_down);
    t[base + layout::PERM_HAS_FACEDOWN_SOURCE_OFFSET] = if has_facedown { 1.0 } else { 0.0 };

    if let Some(h) = handle {
        let is_digimon = permanent.is_digimon_for_rules(&game.card_data, &game.modifiers, h);
        let has_rush = game.has_keyword(h, Keyword::Rush);
        let summoning_sick = is_digimon && placed_this_turn && !has_rush;
        t[base + layout::PERM_SUMMONING_SICK_OFFSET] = if summoning_sick { 1.0 } else { 0.0 };

        let sa_delta = game.security_attack_keyword_bonus(h)
            + game.dynamic_security_attack_aura_bonus(h).unwrap_or(0)
            + game.modifiers.sum(h, ModifierType::SecurityAttackChange);
        t[base + layout::PERM_EFFECTIVE_SA_DELTA_OFFSET] =
            (sa_delta as f32 / 5.0).clamp(-2.0, 2.0);

        let cannot_attack = game.modifiers.has(h, ModifierType::CannotAttack)
            || game.modifiers.has(h, ModifierType::CannotSuspend);
        let cannot_block = game.modifiers.has(h, ModifierType::CannotBlock);
        let cannot_unsuspend = game.cannot_unsuspend(h)
            || game
                .modifiers
                .has(h, ModifierType::CannotUnsuspendInUnsuspendPhase);
        let cannot_be_deleted_battle = game.modifiers.has(h, ModifierType::CannotBeDestroyed)
            || game
                .modifiers
                .has(h, ModifierType::CannotBeDestroyedByBattle);
        let cannot_be_deleted_effect = game.modifiers.has(h, ModifierType::CannotBeDestroyed)
            || game
                .modifiers
                .has(h, ModifierType::CannotBeDestroyedByEffect);
        let immune_opp = game.modifiers.has(h, ModifierType::CannotBeAffected)
            || game
                .modifiers
                .has(h, ModifierType::ImmunityToOpponentEffects);
        let can_attack_unsuspended = game.modifiers.has(h, ModifierType::CanAttackUnsuspended)
            || game
                .modifiers
                .has(h, ModifierType::CanAttackUnsuspendedWithFewerSources);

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

        t[base + layout::PERM_KW_BLOCKER_OFFSET] = bool_f32(game.has_keyword(h, Keyword::Blocker));
        t[base + layout::PERM_KW_RUSH_OFFSET] = bool_f32(has_rush);
        t[base + layout::PERM_KW_JAMMING_OFFSET] = bool_f32(game.has_keyword(h, Keyword::Jamming));
        t[base + layout::PERM_KW_PIERCING_OFFSET] =
            bool_f32(game.has_keyword(h, Keyword::Piercing));
        t[base + layout::PERM_KW_REBOOT_OFFSET] = bool_f32(game.has_keyword(h, Keyword::Reboot));
        t[base + layout::PERM_KW_ALLIANCE_OFFSET] =
            bool_f32(game.has_keyword(h, Keyword::Alliance));
        t[base + layout::PERM_KW_RAID_OFFSET] = bool_f32(game.has_keyword(h, Keyword::Raid));
        t[base + layout::PERM_KW_COLLISION_OFFSET] =
            bool_f32(game.has_keyword(h, Keyword::Collision));
        t[base + layout::PERM_KW_VORTEX_OR_OVERCLOCK_OFFSET] = bool_f32(
            game.has_keyword(h, Keyword::Vortex) || game.has_keyword(h, Keyword::Overclock),
        );
    }

    // Per-permanent legal affordances (only populated for observer's own slots
    // where `action_mask` is non-empty).
    if !action_mask.is_empty() {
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

fn write_v3_own_hand(t: &mut [f32], game: &Game, player_id: PlayerId, mask: &[f32]) {
    let player = game.player(player_id);
    for (idx, card_source) in player.hand.iter().take(v2_lite::OWN_HAND_ROWS).enumerate() {
        let base = layout::OFF_OWN_HAND + idx * v2_lite::OWN_HAND_ROW_SIZE;

        let base_cost = i32::from(card_source.play_cost(&game.card_data));
        let reduction =
            game.declarable_cost_reduction(player_id, card_source.handle(), CostReductionKind::Play);
        let eff_play_cost = (base_cost - reduction).max(0);
        t[base + layout::OWN_HAND_EFFECTIVE_PLAY_COST_OFFSET] =
            (eff_play_cost as f32 / 15.0).min(2.0);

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

        t[base + layout::OWN_HAND_CAN_DIGIVOLVE_BREEDING_OFFSET] = bool_f32(can_evo_breeding);
        t[base + layout::OWN_HAND_CAN_DIGIVOLVE_BATTLE_OFFSET] = bool_f32(can_evo_battle);
        if let Some(cost) = min_evo_cost {
            t[base + layout::OWN_HAND_MIN_DIGIVOLVE_COST_OFFSET] =
                (cost.max(0) as f32 / 10.0).min(2.0);
        }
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

fn write_v3_pending_choice_extras(t: &mut [f32], game: &Game, observer: PlayerId) {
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

    for (row, action_id) in presented_actions
        .iter()
        .take(v2_lite::PENDING_CHOICE_ROWS)
        .enumerate()
    {
        let base = layout::OFF_PENDING_CHOICE_FEATURES + row * v2_lite::PENDING_CHOICE_ROW_SIZE;
        // Exact raw action ID for pointer-head scatter without float rounding.
        t[base + layout::PENDING_RAW_ACTION_ID_OFFSET] = *action_id as f32;

        if let Some(choice) = sel
            .effect_choices
            .as_ref()
            .and_then(|choices| choices.iter().find(|c| c.action_id == *action_id))
        {
            if let Some(source_kind) = choice.source_kind {
                // Multi-hot source_kind encoding (fixes `DigimonAndTamer` and `DigiEgg`).
                match source_kind {
                    EffectSourceKind::DigimonAndTamer => {
                        t[base + layout::PENDING_SOURCE_KIND_START] = 1.0;
                        t[base + layout::PENDING_SOURCE_KIND_START + 1] = 1.0;
                    }
                    EffectSourceKind::DigiEgg => {
                        t[base + layout::PENDING_SOURCE_KIND_DIGIEGG_OFFSET] = 1.0;
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Fair-information remaining unseen card counts per unique card in observer's
/// original decklist: subtracts ONLY copies visibly located in observer's own
/// hand, own trash, own non-facedown battle/breeding stacks & linked cards,
/// own face-up security, and observer-owned revealed cards. Face-down own
/// security and own deck remain pooled in `remaining_unseen` (zero leakage).
fn write_v3_decklist_remaining(
    t: &mut [f32],
    game: &Game,
    player_id: PlayerId,
    registry: &CardRegistry,
) {
    let player = game.player(player_id);
    let mut hand_counts: HashMap<&str, u32> = HashMap::new();
    let mut trash_counts: HashMap<&str, u32> = HashMap::new();
    let mut visible_counts: HashMap<&str, u32> = HashMap::new();

    for card in &player.hand {
        let cid = card.card_id(&game.card_data);
        *hand_counts.entry(cid).or_insert(0) += 1;
        *visible_counts.entry(cid).or_insert(0) += 1;
    }
    for card in &player.trash {
        let cid = card.card_id(&game.card_data);
        *trash_counts.entry(cid).or_insert(0) += 1;
        *visible_counts.entry(cid).or_insert(0) += 1;
    }
    for perm in &player.battle_area {
        count_visible_perm_cards(perm, &game.card_data, &mut visible_counts);
    }
    if let Some(perm) = player.breeding_area.as_ref() {
        count_visible_perm_cards(perm, &game.card_data, &mut visible_counts);
    }
    for card in &player.security {
        if player.face_up_security.contains(&card.card_index) {
            let cid = card.card_id(&game.card_data);
            *visible_counts.entry(cid).or_insert(0) += 1;
        }
    }
    for card in &game.revealed_cards {
        if card.owner == player_id {
            let cid = card.card_id(&game.card_data);
            *visible_counts.entry(cid).or_insert(0) += 1;
        }
    }

    let mut rows = player.original_deck.clone();
    rows.sort_by_key(|row| (registry.get_index(&row.card_id), row.card_id.clone()));

    for (row_index, row) in rows.into_iter().take(layout::DECKLIST_ROWS).enumerate() {
        let base = layout::OFF_OWN_ORIGINAL_DECKLIST + row_index * layout::DECKLIST_ROW_SIZE;
        let vis = visible_counts.get(row.card_id.as_str()).copied().unwrap_or(0);
        let rem = (row.count as u32).saturating_sub(vis);
        let in_hand = hand_counts.get(row.card_id.as_str()).copied().unwrap_or(0);
        let in_trash = trash_counts.get(row.card_id.as_str()).copied().unwrap_or(0);
        t[base + layout::DECKLIST_REMAINING_UNSEEN_OFFSET] = rem as f32 / 4.0;
        t[base + layout::DECKLIST_IN_HAND_OFFSET] = in_hand as f32 / 4.0;
        t[base + layout::DECKLIST_IN_TRASH_OFFSET] = in_trash as f32 / 4.0;
    }
}

fn count_visible_perm_cards<'a>(
    perm: &Permanent,
    card_data: &'a [CardData],
    counts: &mut HashMap<&'a str, u32>,
) {
    for src in &perm.card_sources {
        if !src.face_down {
            *counts.entry(src.card_id(card_data)).or_insert(0) += 1;
        }
    }
    for linked in &perm.linked_cards {
        if !linked.face_down {
            *counts.entry(linked.card_id(card_data)).or_insert(0) += 1;
        }
    }
}

fn permanent_base(player_row: usize, slot: usize) -> usize {
    layout::OFF_PERMANENT_SLOTS
        + (player_row * v2_lite::PERMANENT_SLOTS_PER_PLAYER + slot) * v2_lite::PERMANENT_SLOT_SIZE
}

#[inline]
fn bool_f32(v: bool) -> f32 {
    if v {
        1.0
    } else {
        0.0
    }
}
