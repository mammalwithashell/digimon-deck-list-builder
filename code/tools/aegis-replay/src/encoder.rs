//! Stage 2 converter: steps `digimon_engine::Game` alongside an
//! [`NormalizedTrace`] to emit canonical [`RecordingV1`] JSONL rows
//! (`digimon_engine::dcgo_recording::Row`) aligned with `ACTION_SPACE_SIZE = 2192`.

use std::collections::{HashMap, VecDeque};

use digimon_engine::action::mask::build_action_mask;
use digimon_engine::action::space::{
    decode_attack, decode_breeding_source_select, decode_source_select, encode_attack,
    encode_digivolve, ATTACK_END, ATTACK_START, BREEDING_SELECTION_TARGET,
    BREEDING_SOURCE_SELECT_END, BREEDING_SOURCE_SELECT_START, CONCEDE_GAME, DNA_DIGIVOLVE_START,
    FIELD_EFFECT_END, FIELD_EFFECT_START, HAND_EFFECT_END, HAND_EFFECT_START, HATCH,
    MOVE_FROM_BREEDING, PASS, PLAY_HAND_END, PLAY_HAND_START, SECURITY_TARGET,
    SEL_MY_SECURITY_END, SEL_MY_SECURITY_START, SEL_OPP_SECURITY_END, SEL_OPP_SECURITY_START,
    SEL_REVEAL_END, SEL_REVEAL_START, SOURCE_SELECT_END, SOURCE_SELECT_START, TRASH_EFFECT_END,
    TRASH_EFFECT_START,
};
use digimon_engine::card_data::CardData;
use digimon_engine::dcgo_recording::{
    ActionRow, EncoderFailureRow, FrameTarget, GameEnd, GameStart, RevealRow, Row, SelectionRow,
    SUPPORTED_SCHEMA_VERSION,
};
use digimon_engine::enums::GamePhase;
use digimon_engine::game::Game;
use digimon_engine::rules::Rules;
use digimon_engine::selection::SelectionKind;

use crate::trace::{
    AegisAttackTarget, AegisDecisionResponse, AegisIntent, NormalizedTrace, TraceIntentRow,
    TraceRow,
};

/// Result of converting one normalized Aegis trace into `RecordingV1` rows.
#[derive(Debug, Clone)]
pub struct ConversionResult {
    pub rows: Vec<Row>,
    pub encoded_actions: u32,
    pub encoder_failures: u32,
    pub expanded_plan_steps: u32,
}

/// Queued follow-up step produced when expanding an Aegis batch intent
/// (`OrderTriggersResponse`, multi-target `chooseTargets`, `dnaDigivolve`, etc.)
/// into sequential 1-step-at-a-time engine decisions.
#[derive(Debug, Clone)]
enum PendingPlanStep {
    TriggerKey {
        trigger_key: String,
        card_id_hint: Option<String>,
        optional_preset: Option<bool>,
    },
    OptionalAnswer(bool),
    AcceptReplacement,
    CompleteAcceptedReplacement(Option<String>),
    TargetCardId(String),
    TargetCardInZone {
        card_id: String,
        from_zone: Option<String>,
    },
    MaterialSet(Vec<String>),
    TrashedSourceCardId {
        card_id: String,
        preferred_action: Option<u16>,
    },
    DeDigivolveCount(u32),
    AttackAction(u16),
    DeclineIfOptional,
}

/// Tracks Aegis opaque entity IDs (`instanceId` / `permanentId`) -> printed card IDs
/// and binds Aegis `permanentId`s to physical engine `CardSource.card_index` sets so
/// duplicate top-card permanents on the same field resolve to the exact stack.
#[derive(Default, Clone)]
struct EntityMap {
    by_id: HashMap<String, String>,
    perm_cards: HashMap<String, (u8, Vec<u16>)>,
}

impl EntityMap {
    fn bind_permanent(&mut self, perm_id: &str, player: u8, perm: &digimon_engine::permanent::Permanent) {
        let indices: Vec<u16> = perm.card_sources.iter().map(|c| c.card_index).collect();
        if !indices.is_empty() {
            self.perm_cards.insert(perm_id.to_string(), (player, indices));
        }
    }

    fn slot_for_permanent(&self, game: &Game, player: u8, perm_id: &str, expected_top: Option<&str>) -> Option<u16> {
        let (bound_player, bound_indices) = self.perm_cards.get(perm_id)?;
        if *bound_player != player {
            return None;
        }
        let battle = &game.player(player).battle_area;
        // Prefer slot whose card_sources intersect bound_indices AND top_card matches expected_top.
        if let Some(cid) = expected_top {
            if let Some(pos) = battle.iter().position(|p| {
                source_matches_target(p.top_card(), &game.card_data, cid)
                    && p.card_sources.iter().any(|c| bound_indices.contains(&c.card_index))
            }) {
                return Some(pos as u16);
            }
        }
        battle
            .iter()
            .position(|p| p.card_sources.iter().any(|c| bound_indices.contains(&c.card_index)))
            .map(|pos| pos as u16)
    }

    fn is_breeding_permanent(&self, game: &Game, player: u8, perm_id: &str) -> bool {
        let Some((bound_player, bound_indices)) = self.perm_cards.get(perm_id) else {
            return false;
        };
        if *bound_player != player {
            return false;
        }
        game.player(player)
            .breeding_area
            .as_ref()
            .is_some_and(|p| p.card_sources.iter().any(|c| bound_indices.contains(&c.card_index)))
    }

    fn slot_bound_to_other(&self, perm: &digimon_engine::permanent::Permanent, player: u8, perm_id: &str) -> bool {
        self.perm_cards.iter().any(|(other_id, (bp, indices))| {
            other_id != perm_id
                && *bp == player
                && perm.card_sources.iter().any(|c| indices.contains(&c.card_index))
        })
    }
    fn absorb(&mut self, row: &TraceIntentRow) {
        for (k, v) in &row.resolved_ids {
            self.by_id.insert(k.clone(), v.clone());
        }
        if let Some(cid) = &row.resolved_card_id {
            match &row.intent {
                AegisIntent::PlayCard { instance_id, .. }
                | AegisIntent::Digivolve { instance_id, .. }
                | AegisIntent::DnaDigivolve { instance_id, .. }
                | AegisIntent::LinkCard { instance_id, .. } => {
                    self.by_id.insert(instance_id.clone(), cid.clone());
                }
                AegisIntent::Attack { attacker_permanent_id, .. } => {
                    self.by_id.insert(attacker_permanent_id.clone(), cid.clone());
                }
                AegisIntent::DeclareBlock { blocker_permanent_id } => {
                    self.by_id.insert(blocker_permanent_id.clone(), cid.clone());
                }
                _ => {}
            }
        }
        if let Some(tcid) = &row.resolved_target_card_id {
            match &row.intent {
                AegisIntent::Digivolve { permanent_id, .. } => {
                    self.by_id.insert(permanent_id.clone(), tcid.clone());
                }
                AegisIntent::Attack {
                    target: AegisAttackTarget::Permanent { permanent_id },
                    ..
                } => {
                    self.by_id.insert(permanent_id.clone(), tcid.clone());
                }
                _ => {}
            }
        }
    }

    fn card_id_for<'a>(&'a self, entity_id: &'a str) -> Option<&'a str> {
        self.by_id.get(entity_id).map(String::as_str).or_else(|| {
            // Aegis triggerKeys often look like `"inst-12::BT1-010/ir-0-0"` or `"BT1-010"`
            if let Some((_, rest)) = entity_id.split_once("::") {
                rest.split('/').next()
            } else if entity_id.contains('-') {
                Some(entity_id)
            } else {
                None
            }
        })
    }
}

/// Convert a [`NormalizedTrace`] into canonical `RecordingV1` JSONL rows by
/// driving `digimon_engine::Game` in lockstep.
pub fn convert_trace(
    trace: &NormalizedTrace,
    card_db: &HashMap<String, CardData>,
) -> Result<ConversionResult, String> {
    let start = &trace.start;
    // Mirror `ReplaySession` (`runners/replay.rs`): RecordingV1 decks are stored
    // top-first (index 0 = first drawn/hatched), whereas `Game::new_with_ordered_decks`
    // pops from `.last()`. Reverse main and egg decks separately before passing
    // to `new_with_ordered_decks`, while emitting the un-reversed RecordingV1 lists.
    let mut p0_cards: Vec<String> = start.p0_deck_post_shuffle.iter().rev().cloned().collect();
    if let Some(eggs) = &start.p0_egg_deck {
        p0_cards.extend(eggs.iter().rev().cloned());
    }
    let p1_main_raw = start
        .p1_deck_post_shuffle
        .as_ref()
        .or(start.p1_decklist_composition.as_ref())
        .ok_or_else(|| "trace missing both p1_deck_post_shuffle and p1_decklist_composition".to_string())?;
    let mut p1_cards: Vec<String> = p1_main_raw.iter().rev().cloned().collect();
    if let Some(eggs) = &start.p1_egg_deck {
        p1_cards.extend(eggs.iter().rev().cloned());
    }

    let mut game = Game::new_with_ordered_decks(
        &[p0_cards, p1_cards],
        card_db,
        Rules::standard(),
        Some(0),
        start.first_player,
    )
    .map_err(|e| format!("failed to construct engine game: {e:?}"))?;

    let mut rows: Vec<Row> = Vec::new();
    rows.push(Row::GameStart(GameStart {
        v: SUPPORTED_SCHEMA_VERSION,
        game_id: format!("aegis:{}", start.match_id),
        timestamp: start.timestamp.clone(),
        my_player_id: 0,
        first_player: Some(start.first_player),
        is_ai: start.is_ai,
        my_deck_post_shuffle: start.p0_deck_post_shuffle.clone(),
        opp_deck_post_shuffle: start.p1_deck_post_shuffle.clone(),
        opp_decklist_composition: start.p1_decklist_composition.clone(),
        my_egg_deck: start.p0_egg_deck.clone(),
        opp_egg_deck: start.p1_egg_deck.clone(),
    }));

    let mut entities = EntityMap::default();
    let mut plan_queue: VecDeque<PendingPlanStep> = VecDeque::new();
    let mut consumed_rows = vec![false; trace.rows.len()];
    let mut step_counter: u32 = 0;
    let mut encoded_actions: u32 = 0;
    let mut encoder_failures: u32 = 0;
    let mut expanded_plan_steps: u32 = 0;

    for row_idx in 0..trace.rows.len() {
        if consumed_rows[row_idx] {
            continue;
        }
        let row = &trace.rows[row_idx];
        match row {
            TraceRow::Reveal(rev) => {
                rows.push(Row::Reveal(RevealRow {
                    step: step_counter,
                    actor: rev.owner,
                    card_id: rev.card_id.clone(),
                    source: rev.zone.clone(),
                }));
                step_counter += 1;
            }
            TraceRow::Intent(intent_row) => {
                entities.absorb(intent_row);
                if matches!(intent_row.intent, AegisIntent::Ready | AegisIntent::Other) {
                    continue;
                }

                // Drain any queued sub-steps from a previous batch intent if
                // the engine is still waiting for them.
                drain_plan_queue(
                    &mut game,
                    &trace.rows,
                    row_idx,
                    &entities,
                    &mut plan_queue,
                    &mut rows,
                    &mut step_counter,
                    &mut encoded_actions,
                    &mut expanded_plan_steps,
                );

                let actor = intent_row.seat;

                // Skip stale phase-mismatched intents BEFORE the top-level
                // pending-selection drainer so a stale `EndPhase` from the
                // PREVIOUS turn player (after the engine already auto-rotated
                // turns and opened the new turn player's Start-of-Turn trigger)
                // never declines the new turn player's pending selection via PASS.
                // Note: if `game.turn_player() == actor` and the opponent left an
                // optional reaction prompt open, we DO fall through to the drainer
                // so that prompt is declined and turn rotation completes.
                if game.game_over
                    && matches!(
                        &intent_row.intent,
                        AegisIntent::RespondDecision { .. }
                            | AegisIntent::RespondEvade { .. }
                            | AegisIntent::RespondBarrier { .. }
                            | AegisIntent::RespondCounter { .. }
                            | AegisIntent::RespondAlliance { .. }
                            | AegisIntent::DeclineBlock
                            | AegisIntent::EndPhase { .. }
                    )
                {
                    continue;
                }
                if let AegisIntent::EndPhase { phase } = &intent_row.intent {
                    if phase.as_deref() == Some("Breeding") {
                        let waiting_on_opp_eot = game.turn_player() != actor
                            && game
                                .pending_selection
                                .as_ref()
                                .is_some_and(|p| p.selecting_player == game.turn_player());
                        if !waiting_on_opp_eot
                            && (game.current_phase != GamePhase::Breeding
                                || game.turn_player() != actor)
                        {
                            continue;
                        }
                    } else if game.turn_player() != actor {
                        continue;
                    }
                } else if matches!(
                    &intent_row.intent,
                    AegisIntent::RespondEvade { .. } | AegisIntent::RespondBarrier { .. }
                ) && game.pending_selection.is_none()
                {
                    continue;
                } else if matches!(&intent_row.intent, AegisIntent::RespondAlliance { .. })
                    && game.current_phase != GamePhase::AllianceTiming
                {
                    continue;
                } else if matches!(&intent_row.intent, AegisIntent::RespondCounter { .. })
                    && game.current_phase != GamePhase::CounterTiming
                {
                    continue;
                } else if matches!(&intent_row.intent, AegisIntent::DeclineBlock)
                    && game.current_phase != GamePhase::BlockTiming
                {
                    continue;
                }

                let is_top_level_intent = !matches!(
                    intent_row.intent,
                    AegisIntent::RespondDecision { .. }
                        | AegisIntent::RespondEvade { .. }
                        | AegisIntent::RespondBarrier { .. }
                        | AegisIntent::RespondCounter { .. }
                        | AegisIntent::RespondAlliance { .. }
                        | AegisIntent::DeclareBlock { .. }
                        | AegisIntent::DeclineBlock
                        | AegisIntent::Surrender
                );

                // Stale sub-targets or leftover `TriggerKey`s from a previous main-phase
                // action must never bleed into a later top-level action or fresh `OrderTriggers`.
                if is_top_level_intent
                    || matches!(
                        intent_row.intent,
                        AegisIntent::RespondDecision {
                            response: AegisDecisionResponse::SelectCards { .. }
                                | AegisDecisionResponse::ChooseTargets { .. }
                                | AegisDecisionResponse::OrderCards { .. }
                                | AegisDecisionResponse::OrderTriggers { .. },
                            ..
                        }
                    )
                {
                    if is_top_level_intent
                        || matches!(
                            intent_row.intent,
                            AegisIntent::RespondDecision {
                                response: AegisDecisionResponse::OrderTriggers { .. },
                                ..
                            }
                        )
                    {
                        plan_queue.clear();
                    } else {
                        plan_queue.retain(|s| {
                            matches!(
                                s,
                                PendingPlanStep::TriggerKey { .. }
                                    | PendingPlanStep::DeDigivolveCount(_)
                            )
                        });
                    }
                }

                // If a top-level action arrives while the engine still has an optional
                // follow-up selection (or a single forced auto-target that Aegis didn't log
                // separately) open, resolve/decline it so play advances in lockstep.
                // Never decline an effect-initiated attack prompt (`SelectionKind::Target`)
                // when an incoming `Attack` intent directly answers it.
                if is_top_level_intent {
                    let turn_before = game.turn_player();
                    let mut guard = 0;
                    while let Some(pending) = &game.pending_selection {
                        guard += 1;
                        if guard > 8 {
                            break;
                        }
                        let sel_actor = pending.selecting_player;
                        let waiting_on_opp_eot_for_breeding = matches!(
                            &intent_row.intent,
                            AegisIntent::EndPhase { phase } if phase.as_deref() == Some("Breeding")
                        ) && game.turn_player() != actor
                            && sel_actor == game.turn_player();
                        if sel_actor != actor
                            && !waiting_on_opp_eot_for_breeding
                            && (matches!(&intent_row.intent, AegisIntent::EndPhase { .. })
                                || game.turn_player() != turn_before)
                        {
                            // Once EndPhase or draining rotates the turn to the opponent, never
                            // auto-decline the new turn player's Start-of-Turn prompts.
                            break;
                        }
                        let sel_mask = build_action_mask(&game, sel_actor);
                        if matches!(&intent_row.intent, AegisIntent::Attack { .. })
                            && matches!(pending.kind, SelectionKind::Target | SelectionKind::OwnField)
                            && sel_actor == actor
                            && resolve_intent_action(
                                &game,
                                &sel_mask,
                                actor,
                                intent_row,
                                &entities,
                                &mut VecDeque::new(),
                            )
                            .is_ok()
                        {
                            break;
                        }
                        let can_pass_multipick = matches!(
                            pending.kind,
                            SelectionKind::CountCappedMultiSelect { .. }
                                | SelectionKind::DpBudget { .. }
                                | SelectionKind::PlayCostBudget { .. }
                                | SelectionKind::SourceMulti { .. }
                                | SelectionKind::RevealBucket { .. }
                        );
                        let chosen = if (pending.is_optional || can_pass_multipick)
                            && is_legal(&sel_mask, PASS)
                        {
                            Some(PASS)
                        } else if matches!(pending.kind, SelectionKind::OrderedPermutation { .. })
                            && !upcoming_row_is_order_cards(
                                &trace.rows,
                                &consumed_rows,
                                row_idx + 1,
                                sel_actor,
                                4,
                            )
                        {
                            pending
                                .valid_action_ids
                                .iter()
                                .copied()
                                .find(|&id| id != PASS && is_legal(&sel_mask, id))
                        } else if !pending.is_optional
                            && (all_legal_candidates_already_suspended(&game, pending, &sel_mask)
                                || all_legal_candidates_have_no_sources(&game, pending, &sel_mask))
                        {
                            pending
                                .valid_action_ids
                                .iter()
                                .copied()
                                .find(|&id| id != PASS && is_legal(&sel_mask, id))
                        } else if !pending.is_optional && pending.valid_action_ids.len() == 1 {
                            let sole = pending.valid_action_ids[0];
                            if is_legal(&sel_mask, sole) {
                                Some(sole)
                            } else {
                                None
                            }
                        } else if matches!(pending.kind, SelectionKind::EffectChoice) {
                            pending.effect_choices.as_ref().and_then(|cs| {
                                cs.iter()
                                    .find(|c| {
                                        let lbl = c.label.to_ascii_lowercase();
                                        is_legal(&sel_mask, c.action_id)
                                            && (lbl.contains("don't")
                                                || lbl.contains("decline")
                                                || lbl.contains("do not"))
                                    })
                                    .map(|c| c.action_id)
                            })
                        } else {
                            None
                        };
                        let Some(auto_action) = chosen else {
                            break;
                        };
                        let mem = Some(p0_memory(&game));
                        emit_resolved_step(
                            &game,
                            &mut rows,
                            &mut step_counter,
                            &mut encoded_actions,
                            sel_actor,
                            auto_action,
                            format!("{:?}", game.current_phase),
                            "aegis_converter_plan",
                            true,
                            mem,
                            None,
                        );
                        expanded_plan_steps += 1;
                        let _ = game.decode_action(auto_action, sel_actor);
                        skip_forced_single_ordering_prompts(&mut game);
                    }
                    // If draining optional prompts just auto-rotated the turn (or
                    // left a pending prompt belonging to the new turn player), an
                    // `EndPhase` from the previous turn player is now stale.
                    if let AegisIntent::EndPhase { phase } = &intent_row.intent {
                        let waiting_on_opp_eot = phase.as_deref() == Some("Breeding")
                            && game.turn_player() != actor
                            && game
                                .pending_selection
                                .as_ref()
                                .is_some_and(|p| p.selecting_player == game.turn_player());
                        if !waiting_on_opp_eot
                            && (game.turn_player() != actor
                                || (phase.as_deref() != Some("Breeding")
                                    && game
                                        .pending_selection
                                        .as_ref()
                                        .is_some_and(|p| p.selecting_player != actor)))
                        {
                            continue;
                        }
                    }
                }

                // Redundant optional accept hints emitted by frame reconstruction
                // should be skipped harmlessly when the engine did not open a prompt,
                // or when the engine opened a direct card/target/order selection whose
                // explicit choice row follows right behind in the trace (even across
                // interleaved opponent replacement/trigger decisions or optional hints).
                if let AegisIntent::RespondDecision {
                    decision_id,
                    response: AegisDecisionResponse::Optional { accept: true },
                } = &intent_row.intent
                {
                    let Some(pending) = &game.pending_selection else {
                        continue;
                    };
                    let is_replacement_opt = decision_id.starts_with("replacement/");
                    let is_keyword_opt = decision_id.contains("/keyword/");
                    if matches!(pending.kind, SelectionKind::Replacement) {
                        let card_mismatch = intent_row.resolved_card_id.as_deref().is_some_and(|cid| {
                            if is_keyword_opt {
                                !card_handle_matches_target_or_host(&game, pending.source_card, cid)
                            } else {
                                !pending_source_card_matches(&game, pending, cid)
                            }
                        });
                        if pending.selecting_player == actor
                            && card_mismatch
                            && (upcoming_row_accepts_replacement(
                                &game,
                                pending,
                                &trace.rows,
                                &consumed_rows,
                                row_idx + 1,
                                &entities,
                                4,
                            ) || next_intent_is_order_triggers(
                                &trace.rows,
                                &consumed_rows,
                                row_idx + 1,
                                actor,
                            ))
                        {
                            // A same-seat Optional accept hint for a DIFFERENT card (e.g.
                            // an already-resolved trigger/Option) must never hijack or
                            // decline another card's Replacement prompt when a matching
                            // accept or OrderTriggers follows immediately.
                            continue;
                        }
                    }
                    if matches!(pending.kind, SelectionKind::TriggerOrder) {
                        let sel_actor = pending.selecting_player;
                        let sel_mask = build_action_mask(&game, sel_actor);
                        let has_source_cards = pending
                            .effect_choices
                            .as_ref()
                            .is_some_and(|cs| cs.iter().any(|c| c.source_card.is_some()));
                        let card_mismatch = has_source_cards
                            && intent_row.resolved_card_id.as_deref().is_some_and(|cid| {
                                !pending.effect_choices.as_ref().is_some_and(|cs| {
                                    cs.iter().any(|c| {
                                        c.action_id != PASS
                                            && is_legal(&sel_mask, c.action_id)
                                            && c.source_card.is_some_and(|h| {
                                                if is_keyword_opt {
                                                    card_handle_matches_target_or_host(&game, h, cid)
                                                } else {
                                                    game.card_data_for_handle(h)
                                                        .is_some_and(|cd| card_matches_target(cd, cid))
                                                }
                                            })
                                    })
                                })
                            });
                        if card_mismatch
                            && !is_replacement_opt
                            && ((sel_actor != actor && sel_actor == game.turn_player())
                                || upcoming_row_matches_trigger_order(
                                    &game,
                                    pending,
                                    &sel_mask,
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx + 1,
                                    &entities,
                                    6,
                                )
                                || next_intent_is_order_triggers(
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx + 1,
                                    sel_actor,
                                ))
                        {
                            // A stale Optional accept hint for an unrelated card (same-seat or
                            // cross-seat after turn rotation) must not stall TriggerOrder when
                            // a matching trigger row or OrderTriggers for sel_actor follows.
                            continue;
                        }
                    }
                    if matches!(pending.kind, SelectionKind::OrderedPermutation { .. }) {
                        // Optional accept hints can never legally answer an OrderedPermutation.
                        continue;
                    }
                    if matches!(
                        pending.kind,
                        SelectionKind::Reveal | SelectionKind::RevealBucket { .. }
                    ) && (next_intent_is_order_cards(
                        &trace.rows,
                        &consumed_rows,
                        row_idx + 1,
                        actor,
                    ) || (pending.selecting_player == actor
                        && (!pending.is_optional
                            || intent_row.resolved_card_id.as_deref().is_some_and(|cid| {
                                pending_source_card_matches(&game, pending, cid)
                            }))))
                    {
                        // Optional accept hints can never legally answer Reveal/RevealBucket
                        // (mandatory reveal already opened, same-card redundant trigger hint,
                        // or reveal declined into bottom-deck OrderCards).
                        continue;
                    }
                    if matches!(pending.kind, SelectionKind::EffectChoice) {
                        let sel_actor = pending.selecting_player;
                        let sel_mask = build_action_mask(&game, sel_actor);
                        let multi_affirmative = pending.effect_choices.as_ref().is_some_and(|cs| {
                            cs.iter()
                                .filter(|c| {
                                    c.action_id != PASS
                                        && is_legal(&sel_mask, c.action_id)
                                        && !is_decline_choice_label(&c.label)
                                })
                                .count()
                                >= 2
                        });
                        if multi_affirmative
                            && sel_actor == actor
                            && next_intent_is_modal_followup(
                                &trace.rows,
                                &consumed_rows,
                                row_idx + 1,
                                actor,
                            )
                        {
                            // A multi-branch modal EffectChoice (e.g. "Trash from hand" vs
                            // "Place under Tamer") cannot be disambiguated by Optional{accept:true};
                            // defer to the immediately following SelectCards/ChooseTargets/ChooseOption
                            // row so pick_effect_choice_for_intent uses its decisionId/from_zone.
                            continue;
                        }
                    }
                    if !matches!(
                        pending.kind,
                        digimon_engine::selection::SelectionKind::EffectChoice
                            | digimon_engine::selection::SelectionKind::Replacement
                            | digimon_engine::selection::SelectionKind::TriggerOrder
                    ) {
                        let sel_actor = pending.selecting_player;
                        let sel_mask = build_action_mask(&game, sel_actor);
                        let immediate_select_cards = matches!(
                            pending.kind,
                            SelectionKind::Trash
                                | SelectionKind::Hand
                                | SelectionKind::UnionZone { .. }
                        ) && next_intent_is_select_cards(
                            &trace.rows,
                            &consumed_rows,
                            row_idx + 1,
                            actor,
                        );
                        let immediate_optional_min2_target = is_optional_min2_multipick(&game, pending)
                            && next_intent_is_choose_targets(
                                &trace.rows,
                                &consumed_rows,
                                row_idx + 1,
                                actor,
                            );
                        if sel_actor == actor
                            && (immediate_select_cards
                                || immediate_optional_min2_target
                                || upcoming_row_matches_pending(
                                    &game,
                                    &sel_mask,
                                    sel_actor,
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx + 1,
                                    &entities,
                                    6,
                                ))
                        {
                            continue;
                        }
                    }
                } else if let AegisIntent::RespondDecision {
                    response: AegisDecisionResponse::Optional { accept: false },
                    ..
                } = &intent_row.intent
                {
                    if game.pending_selection.is_none() {
                        continue;
                    }
                } else if let AegisIntent::RespondDecision {
                    response: AegisDecisionResponse::OrderTriggers { order, .. },
                    ..
                } = &intent_row.intent
                {
                    if game.pending_selection.as_ref().is_none_or(|p| {
                        let is_yes_no_effect_choice =
                            matches!(p.kind, digimon_engine::selection::SelectionKind::EffectChoice)
                                && p.effect_choices.as_ref().is_some_and(|cs| {
                                    cs.iter().any(|c| is_decline_choice_label(&c.label))
                                });
                        !matches!(p.kind, digimon_engine::selection::SelectionKind::TriggerOrder)
                            && !is_yes_no_effect_choice
                            && p.selecting_player == actor
                            && order.first().and_then(|k| entities.card_id_for(k)).is_some_and(|cid| {
                                pending_source_card_matches(&game, p, cid)
                            })
                    }) {
                        continue;
                    }
                } else if let AegisIntent::RespondDecision {
                    response: AegisDecisionResponse::OrderCards { .. },
                    ..
                } = &intent_row.intent
                {
                    if game.pending_selection.as_ref().is_none_or(|p| {
                        p.selecting_player != actor
                            || !matches!(
                                p.kind,
                                SelectionKind::OrderedPermutation { .. }
                                    | SelectionKind::Reveal
                                    | SelectionKind::RevealBucket { .. }
                                    | SelectionKind::EffectChoice
                                    | SelectionKind::TriggerOrder
                                    | SelectionKind::Replacement
                            )
                    }) {
                        continue;
                    }
                } else if let AegisIntent::RespondDecision {
                    response: AegisDecisionResponse::ChooseOption { .. },
                    ..
                } = &intent_row.intent
                {
                    if game.pending_selection.is_none() {
                        continue;
                    }
                } else if let AegisIntent::RespondDecision {
                    decision_id,
                    response: AegisDecisionResponse::ChooseTargets { instance_ids },
                } = &intent_row.intent
                {
                    if (decision_id.starts_with("place-tgt-")
                        || decision_id.starts_with("rev-place-tgt-")
                        || decision_id.starts_with("imm-tgt-"))
                        && game.pending_selection.as_ref().is_none_or(|p| {
                            !matches!(
                                p.kind,
                                SelectionKind::OwnField
                                    | SelectionKind::AnyField
                                    | SelectionKind::Target
                            )
                        })
                    {
                        continue;
                    }
                    if (decision_id.starts_with("tgt-")
                        || decision_id.starts_with("del-")
                        || decision_id.starts_with("dedigi-"))
                        && game.pending_selection.as_ref().is_none_or(|p| {
                            (p.selecting_player == game.turn_player() && p.selecting_player != actor)
                                || (matches!(p.kind, SelectionKind::TriggerOrder) && p.is_optional)
                        })
                        && ((decision_id.starts_with("tgt-")
                            && game.pending_selection.as_ref().is_none_or(|p| {
                                p.selecting_player == game.turn_player() && p.selecting_player != actor
                            })
                            && (game.turn_player() != actor
                                || game.current_phase == GamePhase::Breeding))
                            || (!instance_ids.is_empty()
                                && instance_ids.iter().all(|id| {
                                    entities
                                        .card_id_for(id)
                                        .is_some_and(|cid| !card_on_any_field(&game, cid))
                                })))
                    {
                        // Reconstructed off-field or post-turn-rotation target/de-digivolve row
                        // whose effect already resolved without opening another field prompt;
                        // never let a dead off-field `tgt-*` auto-accept an optional TriggerOrder.
                        continue;
                    }
                    if decision_id.starts_with("trash-src-")
                        && game.pending_selection.as_ref().is_none_or(|p| {
                            matches!(
                                p.kind,
                                SelectionKind::TriggerOrder | SelectionKind::Replacement
                            )
                        })
                        && !instance_ids.is_empty()
                        && intent_row
                            .trashed_card_ids
                            .as_ref()
                            .is_some_and(|src_cids| {
                                !src_cids.is_empty()
                                    && entities.card_id_for(&instance_ids[0]).is_some_and(|host_cid| {
                                        let still_present = (0..2u8).any(|pid| {
                                            game.player(pid).battle_area.iter().any(|perm| {
                                                source_matches_target(
                                                    perm.top_card(),
                                                    &game.card_data,
                                                    host_cid,
                                                ) && perm.card_sources.len() > 1
                                                    && perm.card_sources
                                                        [..perm.card_sources.len() - 1]
                                                        .iter()
                                                        .any(|c| {
                                                            src_cids.iter().any(|sc| {
                                                                source_matches_target(
                                                                    c,
                                                                    &game.card_data,
                                                                    sc,
                                                                )
                                                            })
                                                        })
                                            })
                                        });
                                        !still_present
                                    })
                            })
                    {
                        // A reconstructed `trash-src-*` whose trashed digivolution cards are
                        // already gone from under the target permanent (e.g., an automatic
                        // mass-trash like "trash the top 2 digivolution cards of all opponent's
                        // Digimon") has already resolved without a prompt; skip it so it does
                        // not stall a subsequent TriggerOrder/Replacement.
                        continue;
                    }
                }

                // Pre-step "top or bottom of the deck?" EffectChoice before OrderedPermutation
                if let AegisIntent::RespondDecision {
                    response: AegisDecisionResponse::OrderCards { direction, .. },
                    ..
                } = &intent_row.intent
                {
                    if let Some(pending) = &game.pending_selection {
                        if matches!(pending.kind, SelectionKind::EffectChoice)
                            && pending.prompt.to_ascii_lowercase().contains("top or bottom")
                        {
                            let dir = direction.as_deref().unwrap_or("bottom").to_ascii_lowercase();
                            let p_actor = pending.selecting_player;
                            let p_mask = build_action_mask(&game, p_actor);
                            if let Some(choice_id) = pending.effect_choices.as_ref().and_then(|cs| {
                                cs.iter()
                                    .find(|c| {
                                        is_legal(&p_mask, c.action_id)
                                            && c.label.to_ascii_lowercase().contains(&dir)
                                    })
                                    .map(|c| c.action_id)
                            }) {
                                let p_phase = format!("{:?}", game.current_phase);
                                let mem = Some(p0_memory(&game));
                                emit_resolved_step(
                                    &game,
                                    &mut rows,
                                    &mut step_counter,
                                    &mut encoded_actions,
                                    p_actor,
                                    choice_id,
                                    p_phase,
                                    "aegis_converter_plan",
                                    true,
                                    mem,
                                    None,
                                );
                                expanded_plan_steps += 1;
                                let _ = game.decode_action(choice_id, p_actor);
                                skip_forced_single_ordering_prompts(&mut game);
                            }
                        }
                    }
                }

                // Pre-step intermediate mandatory single choices, affirmative pay EffectChoices,
                // optional single-pending TriggerOrders, and declined optional sub-prompts
                // ahead of RespondDecision when resolve_intent_action fails against current prompt.
                if matches!(
                    &intent_row.intent,
                    AegisIntent::RespondDecision {
                        response: AegisDecisionResponse::SelectCards { .. }
                            | AegisDecisionResponse::ChooseTargets { .. }
                            | AegisDecisionResponse::ChooseOption { .. }
                            | AegisDecisionResponse::OrderCards { .. }
                            | AegisDecisionResponse::OrderTriggers { .. }
                            | AegisDecisionResponse::Optional { .. },
                        ..
                    }
                ) {
                    let is_order_triggers = matches!(
                        &intent_row.intent,
                        AegisIntent::RespondDecision {
                            response: AegisDecisionResponse::OrderTriggers { .. },
                            ..
                        }
                    );
                    let is_order_cards = matches!(
                        &intent_row.intent,
                        AegisIntent::RespondDecision {
                            response: AegisDecisionResponse::OrderCards { .. },
                            ..
                        }
                    );
                    let is_select_or_target = matches!(
                        &intent_row.intent,
                        AegisIntent::RespondDecision {
                            response: AegisDecisionResponse::SelectCards { .. }
                                | AegisDecisionResponse::ChooseTargets { .. }
                                | AegisDecisionResponse::ChooseOption { .. },
                            ..
                        }
                    );
                    let is_optional = matches!(
                        &intent_row.intent,
                        AegisIntent::RespondDecision {
                            response: AegisDecisionResponse::Optional { .. },
                            ..
                        }
                    );
                    let is_eot_optional = matches!(
                        &intent_row.intent,
                        AegisIntent::RespondDecision {
                            decision_id,
                            response: AegisDecisionResponse::Optional { .. },
                        } if decision_id.contains("/ir-3-")
                    );
                    let turn_before = game.turn_player();
                    let mut guard = 0;
                    while guard < 8 {
                        guard += 1;
                        let cur_mask = build_action_mask(&game, actor);
                        let declines_min2_multipick = game.pending_selection.as_ref().is_some_and(|p| {
                            let p_mask = build_action_mask(&game, p.selecting_player);
                            is_optional_min2_multipick(&game, p)
                                && is_legal(&p_mask, PASS)
                                && matches!(
                                    &intent_row.intent,
                                    AegisIntent::RespondDecision {
                                        response: AegisDecisionResponse::ChooseTargets { instance_ids },
                                        ..
                                    } if instance_ids.len() == 1
                                )
                                && (!next_immediate_row_is_matching_target(
                                    &game,
                                    &p_mask,
                                    p.selecting_player,
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx + 1,
                                    &entities,
                                ) || ({
                                    let pl = p.prompt.to_ascii_lowercase();
                                    pl.contains("suspend") && !pl.contains("unsuspend")
                                } && matches!(
                                    &intent_row.intent,
                                    AegisIntent::RespondDecision {
                                        response: AegisDecisionResponse::ChooseTargets { instance_ids },
                                        ..
                                    } if instance_ids.iter().all(|id| {
                                        entities.card_id_for(id).is_some_and(|cid| {
                                            all_matching_legal_candidates_suspended(
                                                &game, p, &p_mask, cid,
                                            )
                                        })
                                    })
                                ) && !next_immediate_row_has_unsuspended_target(
                                    &game,
                                    p,
                                    &p_mask,
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx + 1,
                                    &entities,
                                )))
                        });
                        if !declines_min2_multipick
                            && resolve_intent_action(
                                &game,
                                &cur_mask,
                                actor,
                                intent_row,
                                &entities,
                                &mut plan_queue.clone(),
                            )
                            .is_ok()
                        {
                            break;
                        }
                        if game.pending_selection.as_ref().is_some_and(|p| {
                            p.prompt == "Choose which digivolution cost to pay"
                                && game.current_phase == GamePhase::EffectChoice
                        }) {
                            auto_resolve_digivolve_cost_choice(
                                &mut game,
                                &trace.rows,
                                row_idx,
                                actor,
                                intent_row.memory_before.map(i32::from),
                                intent_row.paid_cost,
                                intent_row.resolved_card_id.as_deref(),
                                &mut rows,
                                &mut step_counter,
                                &mut encoded_actions,
                                &mut expanded_plan_steps,
                            );
                            skip_forced_single_ordering_prompts(&mut game);
                            continue;
                        }
                        let Some(pending) = &game.pending_selection else {
                            break;
                        };
                        let sel_actor = pending.selecting_player;
                        if game.turn_player() != turn_before
                            && sel_actor == game.turn_player()
                        {
                            // Turn rotated mid-drain into the new turn player's Start-of-Turn
                            // prompt; stop so their upcoming trace rows answer it.
                            break;
                        }
                        let sel_mask = build_action_mask(&game, sel_actor);

                        let has_legal_non_pass = pending
                            .valid_action_ids
                            .iter()
                            .any(|&id| id != PASS && is_legal(&sel_mask, id));

                        let next_owns_concrete_prompt = matches!(
                            pending.kind,
                            SelectionKind::OwnField
                                | SelectionKind::OppField
                                | SelectionKind::AnyField
                                | SelectionKind::Target
                                | SelectionKind::Hand
                                | SelectionKind::Trash
                                | SelectionKind::Security
                        ) && upcoming_row_matches_pending(
                            &game,
                            &sel_mask,
                            sel_actor,
                            &trace.rows,
                            &consumed_rows,
                            row_idx + 1,
                            &entities,
                            3,
                        );

                        let has_decline_branch = pending.effect_choices.as_ref().is_some_and(|cs| {
                            cs.len() >= 2
                                && cs.iter().any(|c| is_decline_choice_label(&c.label))
                        });
                        let is_cross_seat_opt_choice = matches!(
                            pending.kind,
                            SelectionKind::EffectChoice | SelectionKind::TriggerOrder
                        ) && sel_actor != actor
                            && pending.is_optional
                            && is_legal(&sel_mask, PASS)
                            && !upcoming_row_matches_pending(
                                &game,
                                &sel_mask,
                                sel_actor,
                                &trace.rows,
                                &consumed_rows,
                                row_idx + 1,
                                &entities,
                                4,
                            );

                        let is_keyword_opt = matches!(
                            &intent_row.intent,
                            AegisIntent::RespondDecision { decision_id, .. }
                                if decision_id.contains("/keyword/")
                        );
                        let trigger_match_for_intent = if matches!(pending.kind, SelectionKind::TriggerOrder)
                            && !is_order_triggers
                            && sel_actor == actor
                        {
                            intent_row.resolved_card_id.as_deref().and_then(|cid| {
                                pending.effect_choices.as_ref().and_then(|cs| {
                                    cs.iter()
                                        .find(|c| {
                                            c.action_id != PASS
                                                && is_legal(&sel_mask, c.action_id)
                                                && c.source_card.is_some_and(|h| {
                                                    if is_keyword_opt {
                                                        card_handle_matches_target_or_host(
                                                            &game, h, cid,
                                                        )
                                                    } else {
                                                        game.card_data_for_handle(h).is_some_and(
                                                            |cd| card_matches_target(cd, cid),
                                                        )
                                                    }
                                                })
                                        })
                                        .map(|c| c.action_id)
                                })
                            })
                        } else {
                            None
                        };

                        let trigger_order_card_mismatch =
                            matches!(pending.kind, SelectionKind::TriggerOrder)
                                && pending.effect_choices.as_ref().is_some_and(|cs| {
                                    cs.iter().any(|c| c.source_card.is_some())
                                })
                                && (is_order_triggers
                                    || (is_optional
                                        && !matches!(
                                            &intent_row.intent,
                                            AegisIntent::RespondDecision { decision_id, .. }
                                                if decision_id.starts_with("replacement/")
                                        )
                                        && intent_row.resolved_card_id.is_some()
                                        && trigger_match_for_intent.is_none()));

                        let is_optional_before_pay_cost = pending.is_optional
                            && is_legal(&sel_mask, PASS)
                            && pending.effect_choices.as_ref().is_some_and(|cs| {
                                !cs.is_empty()
                                    && cs.iter().all(|c| {
                                        c.timing
                                            == Some(digimon_engine::enums::EffectTiming::BeforePayCost)
                                    })
                            });

                        let chosen_advance = if is_cross_seat_opt_choice {
                            Some(PASS)
                        } else if is_optional_before_pay_cost
                            && !upcoming_row_matches_trigger_order(
                                &game,
                                pending,
                                &sel_mask,
                                &trace.rows,
                                &consumed_rows,
                                row_idx + 1,
                                &entities,
                                3,
                            )
                        {
                            Some(PASS)
                        } else if trigger_order_card_mismatch
                            && pending.is_optional
                            && is_legal(&sel_mask, PASS)
                            && !upcoming_row_matches_trigger_order(
                                &game,
                                pending,
                                &sel_mask,
                                &trace.rows,
                                &consumed_rows,
                                row_idx + 1,
                                &entities,
                                4,
                            )
                        {
                            Some(PASS)
                        } else if let Some(tid) = trigger_match_for_intent {
                            Some(tid)
                        } else if matches!(pending.kind, SelectionKind::EffectChoice)
                            && pending.effect_choices.as_ref().is_some_and(|cs| {
                                cs.iter().any(|c| c.count_choice.is_some())
                            })
                        {
                            pick_count_choice_for_intent(
                                pending,
                                &sel_mask,
                                intent_row,
                                &trace.rows,
                                &consumed_rows,
                                row_idx,
                            )
                        } else if matches!(pending.kind, SelectionKind::EffectChoice)
                            && (!pending.prompt.to_ascii_lowercase().contains("top or bottom")
                                || pending.prompt.to_ascii_lowercase().contains("security"))
                            && (pending.prompt.trim_end().ends_with('?')
                                || has_decline_branch
                                || pending.prompt.to_ascii_lowercase().contains("area"))
                            && pending.effect_choices.as_ref().is_some_and(|cs| cs.len() >= 2)
                        {
                            let affirmative_count = pending.effect_choices.as_ref().map_or(0, |cs| {
                                cs.iter()
                                    .filter(|c| {
                                        c.action_id != PASS
                                            && is_legal(&sel_mask, c.action_id)
                                            && !is_decline_choice_label(&c.label)
                                    })
                                    .count()
                            });
                            let same_seat_unrelated_yes_no = sel_actor == actor
                                && affirmative_count == 1
                                && is_order_triggers
                                && intent_row.resolved_card_id.as_deref().is_some_and(|cid| {
                                    !pending_source_card_matches(&game, pending, cid)
                                })
                                && !upcoming_row_accepts_replacement(
                                    &game,
                                    pending,
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx + 1,
                                    &entities,
                                    4,
                                );
                            let should_decline_yes_no = has_decline_branch
                                && (sel_actor != actor || same_seat_unrelated_yes_no)
                                && !upcoming_row_matches_pending(
                                    &game,
                                    &sel_mask,
                                    sel_actor,
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx + 1,
                                    &entities,
                                    4,
                                );
                            if should_decline_yes_no {
                                find_decline_effect_choice(pending, &sel_mask)
                            } else {
                                pick_effect_choice_for_intent(
                                    &game,
                                    pending,
                                    &sel_mask,
                                    intent_row,
                                    &entities,
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx + 1,
                                )
                            }
                        } else if !has_legal_non_pass && is_legal(&sel_mask, PASS) {
                            Some(PASS)
                        } else if matches!(pending.kind, SelectionKind::OrderedPermutation { .. })
                            && !is_order_cards
                            && !upcoming_row_is_order_cards(
                                &trace.rows,
                                &consumed_rows,
                                row_idx + 1,
                                sel_actor,
                                4,
                            )
                        {
                            pending
                                .valid_action_ids
                                .iter()
                                .copied()
                                .find(|&id| id != PASS && is_legal(&sel_mask, id))
                        } else if matches!(pending.kind, SelectionKind::TriggerOrder)
                            && !pending.is_optional
                            && matches!(
                                &intent_row.intent,
                                AegisIntent::RespondDecision {
                                    decision_id,
                                    response: AegisDecisionResponse::Optional { accept: true },
                                } if decision_id.starts_with("replacement/")
                            )
                            && pending.effect_choices.as_ref().is_some_and(|cs| {
                                cs.iter()
                                    .filter(|c| !c.is_optional && c.action_id != PASS && is_legal(&sel_mask, c.action_id))
                                    .count()
                                    == 1
                            })
                        {
                            pending.effect_choices.as_ref().and_then(|cs| {
                                cs.iter()
                                    .find(|c| !c.is_optional && c.action_id != PASS && is_legal(&sel_mask, c.action_id))
                                    .map(|c| c.action_id)
                            })
                        } else if !pending.is_optional
                            && (all_legal_candidates_already_suspended(&game, pending, &sel_mask)
                                || all_legal_candidates_have_no_sources(&game, pending, &sel_mask))
                        {
                            // A mandatory "suspend" prompt whose every legal target is already
                            // suspended, or a mandatory "trash digivolution cards" prompt whose
                            // every legal target has 0 digivolution cards, produces no state
                            // change (so Aegis logs no `tgt-*`); advance via the first legal slot.
                            pending
                                .valid_action_ids
                                .iter()
                                .copied()
                                .find(|&id| id != PASS && is_legal(&sel_mask, id))
                        } else if !next_owns_concrete_prompt
                            && pending.valid_action_ids.len() == 1
                            && !matches!(pending.kind, SelectionKind::OrderedPermutation { .. })
                            && !matches!(
                                game.current_phase,
                                GamePhase::AllianceTiming
                                    | GamePhase::CounterTiming
                                    | GamePhase::BlockTiming
                            )
                            && !is_effect_attack_selection(pending)
                            && (!pending.is_optional
                                || (sel_actor == actor
                                    && ((matches!(
                                        pending.kind,
                                        SelectionKind::TriggerOrder | SelectionKind::EffectChoice
                                    ) && !trigger_order_card_mismatch)
                                        || (is_order_triggers
                                        && matches!(pending.kind, SelectionKind::OwnField)
                                        && pending
                                            .prompt
                                            .to_ascii_lowercase()
                                            .contains("arts digivolve"))
                                        || (is_select_or_target
                                            && matches!(
                                                pending.kind,
                                                SelectionKind::OwnField
                                                    | SelectionKind::OppField
                                                    | SelectionKind::Target
                                                    | SelectionKind::Hand
                                            )
                                            && !(matches!(pending.kind, SelectionKind::Hand)
                                                && matches!(
                                                    &intent_row.intent,
                                                    AegisIntent::RespondDecision {
                                                        decision_id,
                                                        response: AegisDecisionResponse::SelectCards { .. },
                                                    } if decision_id.starts_with("eff-play-")
                                                )
                                                && {
                                                    let pl = pending.prompt.to_ascii_lowercase();
                                                    pl.contains("digivolv") && !pl.contains("dna")
                                                })))))
                        {
                            let sole = pending.valid_action_ids[0];
                            (sole != PASS && is_legal(&sel_mask, sole)).then_some(sole)
                        } else if pending.is_optional
                            && is_legal(&sel_mask, PASS)
                            && ((is_effect_attack_selection(pending)
                                && !upcoming_row_is_attack(
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx,
                                    sel_actor,
                                    6,
                                ))
                                || (matches!(pending.kind, SelectionKind::OwnField)
                                    && pending.prompt.to_ascii_lowercase().contains("attack")
                                    && preferred_own_field_slot_for_next_attack(
                                        &game,
                                        &sel_mask,
                                        &trace.rows,
                                        &consumed_rows,
                                        row_idx,
                                        sel_actor,
                                        &entities,
                                    )
                                    .is_none())
                                || (matches!(
                                    game.current_phase,
                                    GamePhase::AllianceTiming
                                        | GamePhase::CounterTiming
                                        | GamePhase::BlockTiming
                                ) && !next_owns_concrete_prompt
                                    && !upcoming_row_answers_combat_timing(
                                        &trace.rows,
                                        &consumed_rows,
                                        row_idx + 1,
                                        sel_actor,
                                        game.current_phase,
                                        4,
                                    )))
                        {
                            Some(PASS)
                        } else if is_order_cards
                            && !next_owns_concrete_prompt
                            && matches!(
                                pending.kind,
                                SelectionKind::Reveal | SelectionKind::RevealBucket { .. }
                            )
                            && is_legal(&sel_mask, PASS)
                        {
                            Some(PASS)
                        } else if matches!(
                            pending.kind,
                            SelectionKind::SourceMulti { min, picked, .. } if picked >= min
                        ) && is_legal(&sel_mask, PASS)
                            && !next_owns_concrete_prompt
                        {
                            // SourceMulti ("trash up to N sources") already satisfied `min`
                            // and the incoming RespondDecision did not match any source:
                            // finish the multi-pick via PASS so the follow-up prompt opens.
                            Some(PASS)
                        } else if is_optional
                            && pending.is_optional
                            && is_legal(&sel_mask, PASS)
                            && pending
                                .prompt
                                .to_ascii_lowercase()
                                .contains("attack target")
                            && intent_row.resolved_card_id.as_deref().is_some_and(|cid| {
                                !pending_source_card_matches(&game, pending, cid)
                            })
                        {
                            // An Optional accept for a different card arriving on an optional
                            // attack-redirect prompt means the attack redirect was declined.
                            Some(PASS)
                        } else if is_optional_min2_multipick(&game, pending)
                            && is_legal(&sel_mask, PASS)
                            && matches!(
                                &intent_row.intent,
                                AegisIntent::RespondDecision {
                                    response: AegisDecisionResponse::ChooseTargets { instance_ids },
                                    ..
                                } if instance_ids.len() == 1
                            )
                            && !next_immediate_row_is_matching_target(
                                &game,
                                &sel_mask,
                                sel_actor,
                                &trace.rows,
                                &consumed_rows,
                                row_idx + 1,
                                &entities,
                            )
                        {
                            // A 1-target ChooseTargets arriving against an optional min>=2
                            // multi-pick (CountCappedMultiSelect or SelectBudgeted field
                            // multi-pick) with no 2nd target following means the multi-target
                            // selection was declined so the single target answers the
                            // follow-up prompt (e.g. BT26-050 suspend-2 vs CannotUnsuspend).
                            Some(PASS)
                        } else if is_optional
                            && pending.is_optional
                            && is_legal(&sel_mask, PASS)
                            && pending
                                .prompt
                                .to_ascii_lowercase()
                                .contains("attack target")
                            && intent_row.resolved_card_id.as_deref().is_some_and(|cid| {
                                !pending_source_card_matches(&game, pending, cid)
                            })
                        {
                            // An Optional accept for a different card arriving on an optional
                            // attack-redirect prompt means the attack redirect was declined.
                            Some(PASS)
                        } else if is_optional_min2_multipick(&game, pending)
                            && is_legal(&sel_mask, PASS)
                            && {
                                let pl = pending.prompt.to_ascii_lowercase();
                                pl.contains("suspend") && !pl.contains("unsuspend")
                            }
                            && matches!(
                                &intent_row.intent,
                                AegisIntent::RespondDecision {
                                    response: AegisDecisionResponse::ChooseTargets { instance_ids },
                                    ..
                                } if instance_ids.len() == 1
                                    && instance_ids.iter().all(|id| {
                                        entities.card_id_for(id).is_some_and(|cid| {
                                            all_matching_legal_candidates_suspended(
                                                &game, pending, &sel_mask, cid,
                                            )
                                        })
                                    })
                            )
                            && !next_immediate_row_has_unsuspended_target(
                                &game,
                                pending,
                                &sel_mask,
                                &trace.rows,
                                &consumed_rows,
                                row_idx + 1,
                                &entities,
                            )
                        {
                            // ChooseTargets targeting already-suspended permanent(s) on an
                            // optional min>=2 "suspend" prompt (with no unsuspended 2nd target
                            // immediately following) means the optional suspend was declined and
                            // the targets belong to the follow-up prompt (e.g. CannotUnsuspend).
                            Some(PASS)
                        } else if (((is_order_triggers || is_order_cards) && !next_owns_concrete_prompt)
                            || (is_select_or_target
                                && matches!(pending.kind, SelectionKind::Replacement)
                                && !upcoming_row_accepts_replacement(
                                    &game,
                                    pending,
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx + 1,
                                    &entities,
                                    4,
                                ))
                            || (matches!(
                                &intent_row.intent,
                                AegisIntent::RespondDecision { decision_id, .. }
                                    if decision_id.starts_with("arts-evo-")
                            ) && matches!(
                                pending.kind,
                                SelectionKind::UnionZone { .. }
                                    | SelectionKind::Hand
                                    | SelectionKind::Trash
                            ) && !next_owns_concrete_prompt)
                            || (is_order_triggers
                                && matches!(pending.kind, SelectionKind::Material)
                                && pending.prompt == "Select DigiXros material"
                                && !next_owns_concrete_prompt)
                            || (is_optional
                                && matches!(pending.kind, SelectionKind::Replacement)
                                && (sel_actor != actor
                                    || (is_eot_optional
                                        && pending.previous_phase == GamePhase::Main)
                                    || intent_row.resolved_card_id.as_deref().is_some_and(|cid| {
                                        !pending_source_card_matches(&game, pending, cid)
                                    }))
                                && !upcoming_row_accepts_replacement(
                                    &game,
                                    pending,
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx + 1,
                                    &entities,
                                    4,
                                ))
                            || (is_optional
                                && matches!(pending.kind, SelectionKind::Hand)
                                && intent_row.resolved_card_id.as_deref().is_some_and(|cid| {
                                    !pending_source_card_matches(&game, pending, cid)
                                })
                                && !upcoming_row_matches_pending(
                                    &game,
                                    &sel_mask,
                                    sel_actor,
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx + 1,
                                    &entities,
                                    4,
                                ))
                            || (matches!(
                                &intent_row.intent,
                                AegisIntent::RespondDecision {
                                    decision_id,
                                    response: AegisDecisionResponse::SelectCards { .. },
                                } if decision_id.starts_with("eff-play-")
                            ) && matches!(pending.kind, SelectionKind::Hand)
                                && {
                                    let pl = pending.prompt.to_ascii_lowercase();
                                    pl.contains("digivolv") && !pl.contains("dna")
                                }
                                && !next_owns_concrete_prompt)
                            || (matches!(
                                &intent_row.intent,
                                AegisIntent::RespondDecision {
                                    response: AegisDecisionResponse::ChooseTargets { instance_ids },
                                    ..
                                } if instance_ids.iter().any(|id| {
                                    entities
                                        .card_id_for(id)
                                        .is_some_and(|cid| card_on_any_field(&game, cid))
                                })
                            ) && matches!(pending.kind, SelectionKind::Hand)
                                && !next_owns_concrete_prompt))
                            && matches!(
                                pending.kind,
                                SelectionKind::Replacement
                                    | SelectionKind::Hand
                                    | SelectionKind::OwnField
                                    | SelectionKind::OppField
                                    | SelectionKind::AnyField
                                    | SelectionKind::Trash
                                    | SelectionKind::Security
                                    | SelectionKind::UnionZone { .. }
                                    | SelectionKind::Material
                                    | SelectionKind::Reveal
                                    | SelectionKind::RevealBucket { .. }
                            )
                            && pending.is_optional
                            && is_legal(&sel_mask, PASS)
                        {
                            Some(PASS)
                        } else if let Some(trash_ret) = pick_unrecorded_trash_return_action(
                            &game,
                            pending,
                            &sel_mask,
                            sel_actor,
                            &trace.rows,
                            &consumed_rows,
                            row_idx,
                            &entities,
                        ) {
                            Some(trash_ret)
                        } else {
                            None
                        };

                        let Some(advance_action) = chosen_advance else {
                            break;
                        };
                        let mem = Some(p0_memory(&game));
                        emit_resolved_step(
                            &game,
                            &mut rows,
                            &mut step_counter,
                            &mut encoded_actions,
                            sel_actor,
                            advance_action,
                            format!("{:?}", game.current_phase),
                            "aegis_converter_plan",
                            true,
                            mem,
                            None,
                        );
                        expanded_plan_steps += 1;
                        let _ = game.decode_action(advance_action, sel_actor);
                        skip_forced_single_ordering_prompts(&mut game);
                    }
                    if (is_order_triggers || is_order_cards || is_optional)
                        && game.pending_selection.is_none()
                    {
                        continue;
                    }
                    // If pre-advance cleared an earlier selection and opened a concrete
                    // non-EffectChoice/Replacement/TriggerOrder prompt of `actor` whose
                    // immediately following trace row directly answers it (e.g. `SelectUnion`
                    // opened right before `eff-play-*`), defer `Optional{accept:true}` so it
                    // does not blindly pick index 0.
                    if matches!(
                        &intent_row.intent,
                        AegisIntent::RespondDecision {
                            response: AegisDecisionResponse::Optional { accept: true },
                            ..
                        }
                    ) {
                        if let Some(pending) = &game.pending_selection {
                            if !matches!(
                                pending.kind,
                                SelectionKind::EffectChoice
                                    | SelectionKind::Replacement
                                    | SelectionKind::TriggerOrder
                            ) && pending.selecting_player == actor
                            {
                                let sel_mask = build_action_mask(&game, actor);
                                let immediate_select_cards = matches!(
                                    pending.kind,
                                    SelectionKind::Trash
                                        | SelectionKind::Hand
                                        | SelectionKind::UnionZone { .. }
                                ) && next_intent_is_select_cards(
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx + 1,
                                    actor,
                                );
                                if immediate_select_cards
                                    || upcoming_row_matches_pending(
                                        &game,
                                        &sel_mask,
                                        actor,
                                        &trace.rows,
                                        &consumed_rows,
                                        row_idx + 1,
                                        &entities,
                                        6,
                                    )
                                {
                                    continue;
                                }
                            }
                        }
                    }
                    if (is_optional || is_order_triggers || is_order_cards)
                        && game.turn_player() != turn_before
                        && game.pending_selection.as_ref().is_some_and(|p| {
                            p.selecting_player == game.turn_player()
                        })
                    {
                        // Draining prior prompts rotated the turn into the new turn player's
                        // Start-of-Turn selection; skip the previous turn's stale Optional/Order.
                        continue;
                    }
                    if game.pending_selection.is_none() {
                        if let AegisIntent::RespondDecision {
                            decision_id,
                            response: AegisDecisionResponse::ChooseTargets { instance_ids },
                        } = &intent_row.intent
                        {
                            let is_place_tgt = decision_id.starts_with("place-tgt-")
                                || decision_id.starts_with("rev-place-tgt-")
                                || decision_id.starts_with("prot-tgt-")
                                || decision_id.starts_with("imm-tgt-");
                            let is_stale_tgt = (decision_id.starts_with("tgt-")
                                || decision_id.starts_with("dedigi-")
                                || decision_id.starts_with("trash-src-")
                                || decision_id.starts_with("arts-evo-"))
                                && (((decision_id.starts_with("tgt-")
                                    || decision_id.starts_with("trash-src-")
                                    || decision_id.starts_with("arts-evo-"))
                                    && (game.turn_player() != actor
                                        || game.current_phase == GamePhase::Breeding
                                        || (1..=3).any(|off| {
                                            consumed_rows
                                                .get(row_idx + off)
                                                .copied()
                                                .unwrap_or(false)
                                        })))
                                    || (!instance_ids.is_empty()
                                        && instance_ids.iter().all(|id| {
                                            entities
                                                .card_id_for(id)
                                                .is_some_and(|cid| !card_on_any_field(&game, cid))
                                        })));
                            if is_place_tgt || is_stale_tgt {
                                continue;
                            }
                        } else if let AegisIntent::RespondDecision {
                            decision_id,
                            response: AegisDecisionResponse::SelectCards { instance_ids },
                        } = &intent_row.intent
                        {
                            // A card played directly from security by its own trigger (e.g.
                            // BT26-082 `[End of Opponent's Turn] play this card from security`)
                            // has no separate card-picker in the engine; skip Aegis's redundant
                            // `eff-play-*` (`from_zone: "security"`) once that card is on field
                            // or while it is face-up in security awaiting EndOfTurn auto-play.
                            if decision_id.starts_with("eff-play-")
                                && intent_row.from_zone.as_deref() == Some("security")
                                && !instance_ids.is_empty()
                                && instance_ids.iter().all(|id| {
                                    entities.card_id_for(id).is_some_and(|cid| {
                                        let p = game.player(actor);
                                        p.battle_area.iter().any(|perm| {
                                            source_matches_target(
                                                perm.top_card(),
                                                &game.card_data,
                                                cid,
                                            )
                                        }) || p.security.iter().any(|c| {
                                            source_matches_target(c, &game.card_data, cid)
                                                && p.face_up_security.contains(&c.card_index)
                                        })
                                    })
                                })
                            {
                                continue;
                            }
                        }
                    }
                    // If a reconstructed single-target ChooseTargets cannot legally answer
                    // the current pending selection (e.g. permanent already left the field,
                    // stale `place-tgt-*` on an attack OwnField prompt, or stale `tgt-*`
                    // targeting an own permanent while OppField is pending) while an
                    // upcoming trace row directly answers the current prompt, skip it.
                    if let AegisIntent::RespondDecision {
                        decision_id,
                        response: AegisDecisionResponse::ChooseTargets { instance_ids },
                    } = &intent_row.intent
                    {
                        if instance_ids.len() == 1 {
                            if let (Some(cid), Some(pending)) =
                                (entities.card_id_for(&instance_ids[0]), &game.pending_selection)
                            {
                                let on_any_field = card_on_any_field(&game, cid);
                                let is_stale_place_on_attack = (decision_id.starts_with("place-tgt-")
                                    || decision_id.starts_with("rev-place-tgt-"))
                                    && matches!(pending.kind, SelectionKind::OwnField)
                                    && pending.prompt.to_ascii_lowercase().contains("attack");
                                let is_stale_tgt_on_field = decision_id.starts_with("tgt-")
                                    && matches!(
                                        pending.kind,
                                        SelectionKind::OwnField
                                            | SelectionKind::OppField
                                            | SelectionKind::AnyField
                                    );
                                let cur_mask = build_action_mask(&game, actor);
                                if (is_stale_place_on_attack
                                    || !on_any_field
                                    || is_stale_tgt_on_field)
                                    && resolve_intent_action(
                                        &game,
                                        &cur_mask,
                                        actor,
                                        intent_row,
                                        &entities,
                                        &mut VecDeque::new(),
                                    )
                                    .is_err()
                                {
                                    if is_stale_place_on_attack {
                                        continue;
                                    }
                                    let sel_actor = pending.selecting_player;
                                    let sel_mask = build_action_mask(&game, sel_actor);
                                    if upcoming_row_matches_pending(
                                        &game,
                                        &sel_mask,
                                        sel_actor,
                                        &trace.rows,
                                        &consumed_rows,
                                        row_idx + 1,
                                        &entities,
                                        3,
                                    ) {
                                        continue;
                                    }
                                }
                            }
                        }
                    }
                }

                // Lookahead + optional concrete-gate recovery when direct resolution fails.
                let mut resolved_result = if let AegisIntent::RespondDecision {
                    response:
                        AegisDecisionResponse::OrderTriggers {
                            order,
                            optional_answers,
                        },
                    ..
                } = &intent_row.intent
                {
                    resolve_order_triggers_with_lookahead(
                        &game,
                        &build_action_mask(&game, actor),
                        actor,
                        order,
                        optional_answers,
                        &entities,
                        &trace.rows,
                        &consumed_rows,
                        row_idx + 1,
                        &mut plan_queue,
                    )
                } else if matches!(
                    &intent_row.intent,
                    AegisIntent::RespondDecision {
                        response: AegisDecisionResponse::Optional { accept: true },
                        ..
                    }
                ) {
                    let cur_mask = build_action_mask(&game, actor);
                    if let Some(slot_act) = preferred_own_field_slot_for_next_attack(
                        &game,
                        &cur_mask,
                        &trace.rows,
                        &consumed_rows,
                        row_idx + 1,
                        actor,
                        &entities,
                    ) {
                        Ok(slot_act)
                    } else {
                        resolve_intent_action(
                            &game,
                            &cur_mask,
                            actor,
                            intent_row,
                            &entities,
                            &mut plan_queue,
                        )
                    }
                } else {
                    resolve_intent_action(
                        &game,
                        &build_action_mask(&game, actor),
                        actor,
                        intent_row,
                        &entities,
                        &mut plan_queue,
                    )
                };

                let recovery_turn_before = game.turn_player();
                if resolved_result.is_err() {
                    let turn_before = recovery_turn_before;
                    let mut recovery_steps = 0;
                    while recovery_steps < 32 && resolved_result.is_err() {
                        let Some(sel_actor) = game.pending_selection.as_ref().map(|p| p.selecting_player) else {
                            break;
                        };
                        if game.turn_player() != turn_before
                            && sel_actor == game.turn_player()
                        {
                            break;
                        }
                        let sel_mask = build_action_mask(&game, sel_actor);
                        // If a removal/delete `AnyField`/`OppField` prompt has no explicit `tgt-*`
                        // row and the immediately waiting intent is the opponent's leave-field /
                        // deletion reaction (`Optional { accept: true }`) naming one of their own
                        // legal permanents, target that opponent permanent instead of letting
                        // lookahead skip past the reaction and hijack a later same-seat row.
                        if actor != sel_actor
                            && matches!(
                                &intent_row.intent,
                                AegisIntent::RespondDecision {
                                    response: AegisDecisionResponse::Optional { accept: true },
                                    ..
                                }
                            )
                        {
                            if let (Some(p), Some(opp_cid)) = (
                                game.pending_selection.as_ref(),
                                intent_row.resolved_card_id.as_deref(),
                            ) {
                                let p_low = p.prompt.to_ascii_lowercase();
                                let is_removal_prompt = p_low.contains("delete")
                                    || p_low.contains("return")
                                    || p_low.contains("trash")
                                    || p_low.contains("bottom")
                                    || p_low.contains("security");
                                if is_removal_prompt
                                    && matches!(p.kind, SelectionKind::AnyField | SelectionKind::OppField)
                                {
                                    let opp_match = p.valid_action_ids.iter().copied().find(|&aid| {
                                        if aid == PASS || !is_legal(&sel_mask, aid) {
                                            return false;
                                        }
                                        let slot = match p.kind {
                                            SelectionKind::AnyField
                                                if (ATTACK_START..ATTACK_END).contains(&aid) =>
                                            {
                                                let (p_owner, s) = decode_attack(aid);
                                                (p_owner == actor as u16).then_some(s as usize)
                                            }
                                            SelectionKind::OppField if (100..114).contains(&aid) => {
                                                Some((aid - 100) as usize)
                                            }
                                            _ => None,
                                        };
                                        slot.and_then(|s| game.player(actor).battle_area.get(s))
                                            .is_some_and(|perm| {
                                                source_matches_target(
                                                    perm.top_card(),
                                                    &game.card_data,
                                                    opp_cid,
                                                )
                                            })
                                    });
                                    if let Some(target_aid) = opp_match {
                                        let mem = Some(p0_memory(&game));
                                        emit_resolved_step(
                                            &game,
                                            &mut rows,
                                            &mut step_counter,
                                            &mut encoded_actions,
                                            sel_actor,
                                            target_aid,
                                            format!("{:?}", game.current_phase),
                                            "aegis_converter_plan",
                                            true,
                                            mem,
                                            None,
                                        );
                                        expanded_plan_steps += 1;
                                        let _ = game.decode_action(target_aid, sel_actor);
                                        skip_forced_single_ordering_prompts(&mut game);
                                        recovery_steps += 1;
                                        resolved_result = resolve_intent_action(
                                            &game,
                                            &build_action_mask(&game, actor),
                                            actor,
                                            intent_row,
                                            &entities,
                                            &mut plan_queue,
                                        );
                                        continue;
                                    }
                                }
                            }
                        }
                        let mut found_cand: Option<(usize, u16, VecDeque<PendingPlanStep>)> = None;
                        let mut fallback_opt_cand: Option<(usize, u16, VecDeque<PendingPlanStep>)> =
                            None;
                        let mut scanned_intents = 0usize;
                        for cand_idx in (row_idx + 1)..trace.rows.len() {
                            if consumed_rows[cand_idx] {
                                continue;
                            }
                            if let TraceRow::Intent(cand_row) = &trace.rows[cand_idx] {
                                if scanned_intents >= 24 {
                                    break;
                                }
                                scanned_intents += 1;
                                // Never pull a decision from a later turn/main-phase
                                // boundary across an EndPhase/Hatch/Move/Play/Digivolve,
                                // except: (a) a same-seat `Attack` answering an open
                                // effect-attack selection, or (b) crossing an opponent's
                                // intents to find `sel_actor`'s mandatory reveal pick.
                                let pending_is_attack_sel =
                                    game.pending_selection.as_ref().is_some_and(|p| {
                                        is_effect_attack_selection(p)
                                            || (matches!(p.kind, SelectionKind::OwnField)
                                                && p.prompt.to_ascii_lowercase().contains("attack"))
                                    });
                                let pending_is_cross_seat_reveal = sel_actor != actor
                                    && game.pending_selection.as_ref().is_some_and(|p| {
                                        matches!(
                                            p.kind,
                                            SelectionKind::Reveal
                                                | SelectionKind::RevealBucket { .. }
                                                | SelectionKind::OrderedPermutation { .. }
                                        )
                                    });
                                if matches!(
                                    cand_row.intent,
                                    AegisIntent::EndPhase { .. }
                                        | AegisIntent::HatchEgg
                                        | AegisIntent::MoveFromBreeding { .. }
                                        | AegisIntent::PlayCard { .. }
                                        | AegisIntent::Digivolve { .. }
                                        | AegisIntent::DnaDigivolve { .. }
                                        | AegisIntent::Attack { .. }
                                        | AegisIntent::Surrender
                                ) {
                                    let allow_attack = pending_is_attack_sel
                                        && cand_row.seat == sel_actor
                                        && matches!(cand_row.intent, AegisIntent::Attack { .. });
                                    let skip_other_seat_for_reveal = pending_is_cross_seat_reveal
                                        && cand_row.seat != sel_actor
                                        && !matches!(
                                            cand_row.intent,
                                            AegisIntent::EndPhase { .. }
                                                | AegisIntent::HatchEgg
                                                | AegisIntent::MoveFromBreeding { .. }
                                                | AegisIntent::Surrender
                                        );
                                    if skip_other_seat_for_reveal {
                                        continue;
                                    }
                                    if !allow_attack {
                                        break;
                                    }
                                }
                                if cand_row.seat == sel_actor {
                                    let is_cand_opt_accept = matches!(
                                        cand_row.intent,
                                        AegisIntent::RespondDecision {
                                            response: AegisDecisionResponse::Optional { accept: true },
                                            ..
                                        }
                                    );
                                    // Never let lookahead hijack an unrelated EffectChoice or
                                    // optional DigiXros Material prompt with a bare Optional accept.
                                    if is_cand_opt_accept {
                                        if let Some(p) = game.pending_selection.as_ref() {
                                            if matches!(p.kind, SelectionKind::Material)
                                                && p.prompt == "Select DigiXros material"
                                            {
                                                continue;
                                            }
                                            if matches!(
                                                p.kind,
                                                SelectionKind::Trash
                                                    | SelectionKind::CountCappedMultiSelect { .. }
                                            ) {
                                                let pl = p.prompt.to_ascii_lowercase();
                                                let is_cont = matches!(
                                                    p.kind,
                                                    SelectionKind::CountCappedMultiSelect { min, max, picked, .. }
                                                        if min == max && picked > 0
                                                ) && pl.is_empty()
                                                    && !p.valid_action_ids.is_empty()
                                                    && p.valid_action_ids.iter().all(|&a| {
                                                        (TRASH_EFFECT_START..TRASH_EFFECT_END)
                                                            .contains(&a)
                                                    });
                                                if is_cont
                                                    || (pl.contains("return")
                                                        && pl.contains("trash")
                                                        && (pl.contains("deck")
                                                            || pl.contains("bottom")
                                                            || pl.contains("top")))
                                                {
                                                    continue;
                                                }
                                            }
                                            if let Some(cid) = cand_row.resolved_card_id.as_deref()
                                            {
                                                if matches!(p.kind, SelectionKind::EffectChoice)
                                                    && !pending_source_card_matches(&game, p, cid)
                                                {
                                                    continue;
                                                }
                                            }
                                        }
                                    }
                                    let mut probe_entities = entities.clone();
                                    probe_entities.absorb(cand_row);
                                    let mut cand_plan = VecDeque::new();
                                    let resolved_cand = if is_cand_opt_accept
                                        && game.pending_selection.as_ref().is_some_and(|p| {
                                            matches!(p.kind, SelectionKind::EffectChoice)
                                                && p.effect_choices.as_ref().is_some_and(|cs| {
                                                    cs.iter()
                                                        .filter(|c| {
                                                            let lbl = c.label.to_ascii_lowercase();
                                                            c.action_id != PASS
                                                                && is_legal(&sel_mask, c.action_id)
                                                                && !lbl.contains("don't")
                                                                && !lbl.contains("decline")
                                                                && !lbl.contains("do not")
                                                        })
                                                        .count()
                                                        >= 2
                                                })
                                        }) {
                                        let p = game.pending_selection.as_ref().unwrap();
                                        pick_effect_choice_for_intent(
                                            &game,
                                            p,
                                            &sel_mask,
                                            cand_row,
                                            &probe_entities,
                                            &trace.rows,
                                            &consumed_rows,
                                            cand_idx + 1,
                                        )
                                        .ok_or_else(|| "no modal effect choice".to_string())
                                    } else {
                                        resolve_intent_action(
                                            &game,
                                            &sel_mask,
                                            sel_actor,
                                            cand_row,
                                            &probe_entities,
                                            &mut cand_plan,
                                        )
                                    };
                                    if let Ok(cand_action) = resolved_cand {
                                        // On concrete card/field prompts, prefer an explicit
                                        // ChooseTargets/SelectCards row over a bare Optional
                                        // hint; keep the Optional only as fallback if no explicit
                                        // row in the scan window matches.
                                        let prefer_explicit_over_opt = is_cand_opt_accept
                                            && game.pending_selection.as_ref().is_some_and(|p| {
                                                matches!(
                                                    p.kind,
                                                    SelectionKind::OwnField
                                                        | SelectionKind::OppField
                                                        | SelectionKind::AnyField
                                                        | SelectionKind::Target
                                                        | SelectionKind::Hand
                                                        | SelectionKind::Trash
                                                        | SelectionKind::UnionZone { .. }
                                                        | SelectionKind::Material
                                                        | SelectionKind::SourceMulti { .. }
                                                        | SelectionKind::Security
                                                        | SelectionKind::CountCappedMultiSelect { .. }
                                                )
                                            });
                                        if prefer_explicit_over_opt {
                                            if fallback_opt_cand.is_none() {
                                                fallback_opt_cand =
                                                    Some((cand_idx, cand_action, cand_plan));
                                            }
                                            continue;
                                        }
                                        found_cand = Some((cand_idx, cand_action, cand_plan));
                                        break;
                                    }
                                }
                            }
                        }
                        if found_cand.is_none() {
                            found_cand = fallback_opt_cand;
                        }

                        if let Some((cand_idx, cand_action, mut cand_plan)) = found_cand {
                            consumed_rows[cand_idx] = true;
                            if let TraceRow::Intent(cand_row) = &trace.rows[cand_idx] {
                                entities.absorb(cand_row);
                                let cand_mem = if game.pending_selection.is_none() {
                                    cand_row
                                        .memory_before
                                        .map(i32::from)
                                        .or_else(|| Some(p0_memory(&game)))
                                } else {
                                    Some(p0_memory(&game))
                                };
                                emit_resolved_step(
                                    &game,
                                    &mut rows,
                                    &mut step_counter,
                                    &mut encoded_actions,
                                    sel_actor,
                                    cand_action,
                                    format!("{:?}", game.current_phase),
                                    "aegis_converter_lookahead",
                                    false,
                                    cand_mem,
                                    cand_row.resolved_card_id.clone(),
                                );
                                record_pre_action_permanent_binding(
                                    &game,
                                    cand_row,
                                    cand_action,
                                    &mut entities,
                                );
                                let _ = game.decode_action(cand_action, sel_actor);
                                auto_resolve_digivolve_cost_choice(
                                    &mut game,
                                    &trace.rows,
                                    cand_idx + 1,
                                    sel_actor,
                                    cand_mem,
                                    cand_row.paid_cost,
                                    cand_row.resolved_card_id.as_deref(),
                                    &mut rows,
                                    &mut step_counter,
                                    &mut encoded_actions,
                                    &mut expanded_plan_steps,
                                );
                                skip_forced_single_ordering_prompts(&mut game);
                                drain_plan_queue(
                                    &mut game,
                                    &trace.rows,
                                    cand_idx + 1,
                                    &entities,
                                    &mut cand_plan,
                                    &mut rows,
                                    &mut step_counter,
                                    &mut encoded_actions,
                                    &mut expanded_plan_steps,
                                );
                                skip_forced_single_ordering_prompts(&mut game);
                            }
                            recovery_steps += 1;
                            if matches!(
                                &intent_row.intent,
                                AegisIntent::RespondDecision {
                                    response: AegisDecisionResponse::Optional { accept: true },
                                    ..
                                }
                            ) && game.pending_selection.as_ref().is_some_and(|p| {
                                !matches!(
                                    p.kind,
                                    SelectionKind::EffectChoice
                                        | SelectionKind::Replacement
                                        | SelectionKind::TriggerOrder
                                ) && p.selecting_player == actor && {
                                    let p_mask = build_action_mask(&game, actor);
                                    (matches!(
                                        p.kind,
                                        SelectionKind::Trash
                                            | SelectionKind::Hand
                                            | SelectionKind::UnionZone { .. }
                                    ) && next_intent_is_select_cards(
                                        &trace.rows,
                                        &consumed_rows,
                                        row_idx + 1,
                                        actor,
                                    )) || upcoming_row_matches_pending(
                                        &game,
                                        &p_mask,
                                        actor,
                                        &trace.rows,
                                        &consumed_rows,
                                        row_idx + 1,
                                        &entities,
                                        6,
                                    )
                                }
                            }) {
                                resolved_result = Err("deferred optional accept to upcoming card/target row".to_string());
                                break;
                            }
                            resolved_result = resolve_intent_action(
                                &game,
                                &build_action_mask(&game, actor),
                                actor,
                                intent_row,
                                &entities,
                                &mut plan_queue,
                            );
                            continue;
                        }

                        // No upcoming row answered this pending prompt: decline optional
                        // DigiXros material prompts, unaccepted Replacement prompts, or
                        // cross-seat optional EffectChoice prompts left unconsumed by Aegis.
                        let decline_action = game.pending_selection.as_ref().and_then(|p| {
                            if matches!(p.kind, SelectionKind::TriggerOrder)
                                && !upcoming_row_matches_trigger_order(
                                    &game,
                                    p,
                                    &sel_mask,
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx + 1,
                                    &entities,
                                    4,
                                )
                            {
                                if p.is_optional && is_legal(&sel_mask, PASS) {
                                    return Some(PASS);
                                }
                                if !p.is_optional {
                                    if let Some(mandatory_id) =
                                        p.effect_choices.as_ref().and_then(|cs| {
                                            cs.iter()
                                                .find(|c| {
                                                    !c.is_optional
                                                        && c.action_id != PASS
                                                        && is_legal(&sel_mask, c.action_id)
                                                })
                                                .map(|c| c.action_id)
                                        })
                                    {
                                        return Some(mandatory_id);
                                    }
                                }
                            }
                            if matches!(p.kind, SelectionKind::EffectChoice) && sel_actor != actor {
                                if let Some(decline_id) = find_decline_effect_choice(p, &sel_mask) {
                                    if !upcoming_row_matches_pending(
                                        &game,
                                        &sel_mask,
                                        sel_actor,
                                        &trace.rows,
                                        &consumed_rows,
                                        row_idx + 1,
                                        &entities,
                                        4,
                                    ) {
                                        return Some(decline_id);
                                    }
                                }
                            }
                            if !p.is_optional
                                && (all_legal_candidates_already_suspended(&game, p, &sel_mask)
                                    || all_legal_candidates_have_no_sources(&game, p, &sel_mask))
                            {
                                if let Some(first_id) = p
                                    .valid_action_ids
                                    .iter()
                                    .copied()
                                    .find(|&id| id != PASS && is_legal(&sel_mask, id))
                                {
                                    return Some(first_id);
                                }
                            }
                            if !p.is_optional
                                && p.valid_action_ids.len() == 1
                                && !matches!(p.kind, SelectionKind::OrderedPermutation { .. })
                            {
                                let sole = p.valid_action_ids[0];
                                if sole != PASS && is_legal(&sel_mask, sole) {
                                    return Some(sole);
                                }
                            }
                            if let Some(trash_ret) = pick_unrecorded_trash_return_action(
                                &game,
                                p,
                                &sel_mask,
                                sel_actor,
                                &trace.rows,
                                &consumed_rows,
                                row_idx + 1,
                                &entities,
                            ) {
                                return Some(trash_ret);
                            }
                            if !p.is_optional || !is_legal(&sel_mask, PASS) {
                                return None;
                            }
                            if matches!(p.kind, SelectionKind::Material)
                                && p.prompt == "Select DigiXros material"
                            {
                                return Some(PASS);
                            }
                            if matches!(p.kind, SelectionKind::Replacement)
                                && !upcoming_row_accepts_replacement(
                                    &game,
                                    p,
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx + 1,
                                    &entities,
                                    4,
                                )
                            {
                                return Some(PASS);
                            }
                            if matches!(
                                p.kind,
                                SelectionKind::EffectChoice
                                    | SelectionKind::Hand
                                    | SelectionKind::UnionZone { .. }
                                    | SelectionKind::OwnField
                                    | SelectionKind::OppField
                                    | SelectionKind::AnyField
                                    | SelectionKind::Target
                                    | SelectionKind::Trash
                                    | SelectionKind::Security
                                    | SelectionKind::Reveal
                                    | SelectionKind::RevealBucket { .. }
                            ) && (sel_actor != actor
                                || is_top_level_intent
                                || matches!(
                                    &intent_row.intent,
                                    AegisIntent::RespondDecision {
                                        response: AegisDecisionResponse::OrderTriggers { .. },
                                        ..
                                    }
                                )
                                || (matches!(p.kind, SelectionKind::Hand)
                                    && matches!(
                                        &intent_row.intent,
                                        AegisIntent::RespondDecision {
                                            response: AegisDecisionResponse::ChooseTargets { .. },
                                            ..
                                        }
                                    )))
                                && !upcoming_row_matches_pending(
                                    &game,
                                    &sel_mask,
                                    sel_actor,
                                    &trace.rows,
                                    &consumed_rows,
                                    row_idx + 1,
                                    &entities,
                                    4,
                                )
                            {
                                return Some(PASS);
                            }
                            None
                        });
                        if let Some(pass_action) = decline_action {
                            let mem = Some(p0_memory(&game));
                            emit_resolved_step(
                                &game,
                                &mut rows,
                                &mut step_counter,
                                &mut encoded_actions,
                                sel_actor,
                                pass_action,
                                format!("{:?}", game.current_phase),
                                "aegis_converter_plan",
                                true,
                                mem,
                                None,
                            );
                            expanded_plan_steps += 1;
                            let _ = game.decode_action(pass_action, sel_actor);
                            skip_forced_single_ordering_prompts(&mut game);
                            recovery_steps += 1;
                            if matches!(
                                &intent_row.intent,
                                AegisIntent::RespondDecision {
                                    response: AegisDecisionResponse::Optional { accept: true },
                                    ..
                                }
                            ) && game.pending_selection.as_ref().is_some_and(|p| {
                                !matches!(
                                    p.kind,
                                    SelectionKind::EffectChoice
                                        | SelectionKind::Replacement
                                        | SelectionKind::TriggerOrder
                                ) && p.selecting_player == actor && {
                                    let p_mask = build_action_mask(&game, actor);
                                    (matches!(
                                        p.kind,
                                        SelectionKind::Trash
                                            | SelectionKind::Hand
                                            | SelectionKind::UnionZone { .. }
                                    ) && next_intent_is_select_cards(
                                        &trace.rows,
                                        &consumed_rows,
                                        row_idx + 1,
                                        actor,
                                    )) || upcoming_row_matches_pending(
                                        &game,
                                        &p_mask,
                                        actor,
                                        &trace.rows,
                                        &consumed_rows,
                                        row_idx + 1,
                                        &entities,
                                        6,
                                    )
                                }
                            }) {
                                resolved_result = Err("deferred optional accept to upcoming card/target row".to_string());
                                break;
                            }
                            resolved_result = resolve_intent_action(
                                &game,
                                &build_action_mask(&game, actor),
                                actor,
                                intent_row,
                                &entities,
                                &mut plan_queue,
                            );
                            continue;
                        }
                        break;
                    }
                }

                // If lookahead drained the pending selection completely (or rotated the turn
                // into the opponent's Start-of-Turn prompt) while recovering around a
                // redundant Optional accept/decline hint or stale EndPhase, skip it harmlessly.
                if resolved_result.is_err()
                    && matches!(&intent_row.intent, AegisIntent::EndPhase { .. })
                    && game.turn_player() != actor
                {
                    continue;
                }
                if resolved_result.is_err()
                    && game.current_phase == GamePhase::Main
                    && game.pending_selection.is_none()
                    && matches!(
                        &intent_row.intent,
                        AegisIntent::ActivateEffect { effect_key, .. }
                            if !effect_key.contains("/ir-25-") && !effect_key.contains("/ir-27-")
                    )
                {
                    // Stage 1 may emit `activateEffect` for an already-resolved triggered
                    // effect (e.g. a `[Counter]` / `[When Digivolving]` key) rather than a
                    // `[Main]` (`/ir-25-`) or `<Delay>` (`/ir-27-`) declaration; skip when stale.
                    continue;
                }
                if resolved_result.is_err()
                    && (game.pending_selection.is_none()
                        || game.pending_selection.as_ref().is_some_and(|p| {
                            (p.selecting_player == game.turn_player()
                                && (p.selecting_player != actor
                                    || game.turn_player() != recovery_turn_before))
                                || (matches!(
                                    &intent_row.intent,
                                    AegisIntent::RespondDecision {
                                        response: AegisDecisionResponse::Optional { accept: true },
                                        ..
                                    }
                                ) && !matches!(
                                    p.kind,
                                    SelectionKind::EffectChoice
                                        | SelectionKind::Replacement
                                        | SelectionKind::TriggerOrder
                                ) && p.selecting_player == actor && {
                                    let p_mask = build_action_mask(&game, actor);
                                    (matches!(
                                        p.kind,
                                        SelectionKind::Trash
                                            | SelectionKind::Hand
                                            | SelectionKind::UnionZone { .. }
                                    ) && next_intent_is_select_cards(
                                        &trace.rows,
                                        &consumed_rows,
                                        row_idx + 1,
                                        actor,
                                    )) || upcoming_row_matches_pending(
                                        &game,
                                        &p_mask,
                                        actor,
                                        &trace.rows,
                                        &consumed_rows,
                                        row_idx + 1,
                                        &entities,
                                        6,
                                    )
                                })
                        }))
                    && matches!(
                        &intent_row.intent,
                        AegisIntent::RespondDecision {
                            response: AegisDecisionResponse::Optional { .. }
                                | AegisDecisionResponse::OrderTriggers { .. }
                                | AegisDecisionResponse::OrderCards { .. },
                            ..
                        } | AegisIntent::RespondEvade { .. }
                            | AegisIntent::RespondBarrier { .. }
                    )
                {
                    continue;
                }
                if resolved_result.is_err() && game.pending_selection.is_none() {
                    if let AegisIntent::RespondDecision {
                        decision_id,
                        response: AegisDecisionResponse::ChooseTargets { instance_ids },
                    } = &intent_row.intent
                    {
                        let is_stale_post_tgt = (decision_id.starts_with("tgt-")
                            || decision_id.starts_with("trash-src-")
                            || decision_id.starts_with("arts-evo-"))
                            && ((1..=3).any(|off| {
                                consumed_rows
                                    .get(row_idx + off)
                                    .copied()
                                    .unwrap_or(false)
                            })
                                || (game.turn_player() != actor
                                    || game.current_phase == GamePhase::Breeding)
                                || (!instance_ids.is_empty()
                                    && instance_ids.iter().all(|id| {
                                        entities
                                            .card_id_for(id)
                                            .is_some_and(|cid| !card_on_any_field(&game, cid))
                                    })));
                        if is_stale_post_tgt {
                            continue;
                        }
                    }
                }

                let phase_name = format!("{:?}", game.current_phase);

                match resolved_result {
                    Ok(action_id) => {
                        let memory_before = if game.pending_selection.is_none()
                            && !matches!(intent_row.intent, AegisIntent::Surrender)
                        {
                            intent_row
                                .memory_before
                                .map(i32::from)
                                .or_else(|| Some(p0_memory(&game)))
                        } else {
                            Some(p0_memory(&game))
                        };
                        emit_resolved_step(
                            &game,
                            &mut rows,
                            &mut step_counter,
                            &mut encoded_actions,
                            actor,
                            action_id,
                            phase_name,
                            "aegis_converter",
                            false,
                            memory_before,
                            intent_row.resolved_card_id.clone(),
                        );
                        record_pre_action_permanent_binding(
                            &game,
                            intent_row,
                            action_id,
                            &mut entities,
                        );
                        let _ = game.decode_action(action_id, actor);
                        record_permanent_binding(&game, actor, intent_row, action_id, &mut entities);

                        // Auto-resolve engine-internal multi-route digivolve cost picker
                        // ("Choose which digivolution cost to pay") whether opened by manual
                        // or effect-initiated digivolve, matching `ReplayDriver`'s cheapest-route rule.
                        auto_resolve_digivolve_cost_choice(
                            &mut game,
                            &trace.rows,
                            row_idx + 1,
                            actor,
                            memory_before,
                            intent_row.paid_cost,
                            intent_row.resolved_card_id.as_deref(),
                            &mut rows,
                            &mut step_counter,
                            &mut encoded_actions,
                            &mut expanded_plan_steps,
                        );
                        if let Some(part_actor) = skip_forced_single_ordering_prompts(&mut game) {
                            consume_partition_source_plays(
                                &trace.rows,
                                &mut consumed_rows,
                                row_idx + 1,
                                part_actor,
                            );
                        }

                        // Immediately drain any sub-steps queued by this batch intent
                        drain_plan_queue(
                            &mut game,
                            &trace.rows,
                            row_idx + 1,
                            &entities,
                            &mut plan_queue,
                            &mut rows,
                            &mut step_counter,
                            &mut encoded_actions,
                            &mut expanded_plan_steps,
                        );
                        if let Some(part_actor) = skip_forced_single_ordering_prompts(&mut game) {
                            consume_partition_source_plays(
                                &trace.rows,
                                &mut consumed_rows,
                                row_idx + 1,
                                part_actor,
                            );
                        }
                    }
                    Err(reason) => {
                        rows.push(Row::EncoderFailure(EncoderFailureRow {
                            step: step_counter,
                            actor,
                            phase: phase_name,
                            source: "aegis_converter".to_string(),
                            reason,
                            raw_value: serde_json::to_string(&intent_row.intent).unwrap_or_default(),
                            card_id: intent_row.resolved_card_id.clone(),
                        }));
                        step_counter += 1;
                        encoder_failures += 1;
                    }
                }
            }
            TraceRow::MatchStart(_) | TraceRow::MatchEnd(_) => {}
        }
    }

    // If the trace ended on a lethal direct attack while optional combat/trigger
    // timings (e.g. TriggerOrder / CounterTiming / BlockTiming) remained open,
    // decline them via PASS so the engine finishes resolving the game-winning attack.
    if !game.game_over && trace.end.as_ref().and_then(|e| e.winner).is_some() {
        let mut end_guard = 0;
        while !game.game_over && end_guard < 8 {
            end_guard += 1;
            let Some(pending) = &game.pending_selection else {
                break;
            };
            let sel_actor = pending.selecting_player;
            let sel_mask = build_action_mask(&game, sel_actor);
            let next_act = if pending.is_optional && is_legal(&sel_mask, PASS) {
                Some(PASS)
            } else if !pending.is_optional && pending.valid_action_ids.len() == 1 {
                let sole = pending.valid_action_ids[0];
                (sole != PASS && is_legal(&sel_mask, sole)).then_some(sole)
            } else {
                None
            };
            let Some(act) = next_act else {
                break;
            };
            let mem = Some(p0_memory(&game));
            emit_resolved_step(
                &game,
                &mut rows,
                &mut step_counter,
                &mut encoded_actions,
                sel_actor,
                act,
                format!("{:?}", game.current_phase),
                "aegis_converter_plan",
                true,
                mem,
                None,
            );
            expanded_plan_steps += 1;
            let _ = game.decode_action(act, sel_actor);
            skip_forced_single_ordering_prompts(&mut game);
        }
    }

    let winner = trace
        .end
        .as_ref()
        .and_then(|e| e.winner)
        .or_else(|| game.winner);
    rows.push(Row::GameEnd(GameEnd {
        winner: winner.map(|w| w as i8).unwrap_or(-1),
        total_steps: step_counter,
        reason: trace
            .end
            .as_ref()
            .filter(|e| !e.reason.is_empty())
            .map(|e| e.reason.clone())
            .unwrap_or_else(|| "aegis_converted".to_string()),
    }));

    Ok(ConversionResult {
        rows,
        encoded_actions,
        encoder_failures,
        expanded_plan_steps,
    })
}

fn emit_resolved_step(
    game: &Game,
    rows: &mut Vec<Row>,
    step_counter: &mut u32,
    encoded_actions: &mut u32,
    actor: u8,
    action_id: u16,
    phase: String,
    source: &str,
    inferred: bool,
    memory: Option<i32>,
    card_id: Option<String>,
) {
    if let Some(pending) = game
        .pending_selection
        .as_ref()
        .filter(|p| p.card_choice.is_some())
    {
        let is_cancel = action_id == PASS;
        let resolved_cid = if is_cancel {
            None
        } else {
            digimon_engine::action::explain::explain_action(game, actor, action_id)
                .card_id
                .or(card_id)
        };
        // In RecordingV1 (`dcgo-replay`), a `SourceMulti` ("trash up to N sources")
        // multi-pick is represented as ONE `SelectCardEffect` row carrying all
        // picked `card_ids` (and `ReplayDriver` automatically spends any trailing
        // `PASS` once `card_ids` are exhausted). Coalesce subsequent picks (`picked > 0`)
        // onto the active `SelectCardEffect` row instead of emitting separate 1-card
        // rows that `ReplayDriver` would prematurely close after pick 1.
        let is_multipick_continuation = match pending.kind {
            SelectionKind::SourceMulti { picked, .. }
            | SelectionKind::CountCappedMultiSelect { picked, .. }
            | SelectionKind::DpBudget { picked, .. }
            | SelectionKind::PlayCostBudget { picked, .. }
            | SelectionKind::RevealBucket { picked, .. } => picked > 0,
            _ => false,
        };
        if is_multipick_continuation {
            if let Some(Row::Selection(prev)) = rows.last_mut() {
                if prev.actor == actor
                    && prev.prompt == "SelectCardEffect"
                    && prev.phase == phase
                {
                    if is_cancel {
                        // `ReplayDriver` appends trailing `PASS` automatically.
                        return;
                    }
                    if let Some(cid) = resolved_cid {
                        prev.card_ids.get_or_insert_with(Vec::new).push(cid);
                        prev.engine_action = None;
                        return;
                    }
                }
            }
        }
        rows.push(Row::Selection(SelectionRow {
            step: *step_counter,
            actor,
            prompt: "SelectCardEffect".to_string(),
            phase,
            targets: None,
            card_ids: resolved_cid.map(|c| vec![c]),
            card_indexes: None,
            indexes: None,
            count: None,
            candidates: None,
            int_value: None,
            bool_value: None,
            chosen_effect_card: None,
            engine_action: Some(action_id),
            chosen_effect_name: None,
            unstamped: false,
            cancel: is_cancel.then_some(true),
            board_p0: None,
            board_p1: None,
            memory,
            mechanic: None,
            zone: None,
        }));
    } else {
        rows.push(Row::Action(ActionRow {
            step: *step_counter,
            actor,
            action_id,
            phase,
            source: source.to_string(),
            inferred,
            board_p0: None,
            board_p1: None,
            memory,
            card_id: if game.pending_selection.is_none() {
                card_id
            } else {
                None
            },
            card_index: None,
            operand_card_index: None,
            operand_card_index_source: None,
            attack_target_card_index: None,
            memory_before: memory,
        }));
    }
    *step_counter += 1;
    *encoded_actions += 1;
}

/// Mirror `ReplayDriver::answer_forced_single_ordering_prompt` (`runners/replay.rs`):
/// silently advance mandatory 1-option `OrderedPermutation { remaining: 1 }` or
/// lone mandatory `TriggerOrder` prompts without emitting a Row, because
/// `DcgoAdapter` automatically resolves them before the next recorded step.
/// Returns `Some(selecting_player)` if `<Partition>` silent-pick resolved one
/// or more source-play picks so callers can consume Aegis's corresponding
/// `eff-play-*` (`from_zone: "digivolutionCards"`) trace rows.
fn skip_forced_single_ordering_prompts(game: &mut Game) -> Option<u8> {
    let mut partition_actor: Option<u8> = None;
    let mut guard = 0;
    while guard < 12 {
        guard += 1;
        if let Some(pending) = game.pending_selection.as_ref() {
            let is_forced_order = matches!(
                pending.kind,
                SelectionKind::OrderedPermutation { remaining: 1 } | SelectionKind::TriggerOrder
            );
            if is_forced_order && !pending.is_optional && pending.valid_action_ids.len() == 1 {
                let (actor, action) = (pending.selecting_player, pending.valid_action_ids[0]);
                game.decode_action(action, actor);
                continue;
            }
            if let Some(action) =
                digimon_engine::cards::keyword_effects::partition_dcgo_silent_pick(game)
            {
                let actor = pending.selecting_player;
                partition_actor = Some(actor);
                game.decode_action(action, actor);
                continue;
            }
        }
        break;
    }
    partition_actor
}

fn consume_partition_source_plays(
    trace_rows: &[TraceRow],
    consumed_rows: &mut [bool],
    start_idx: usize,
    actor: u8,
) {
    let mut consumed_count = 0usize;
    let mut scanned = 0usize;
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        if consumed_count >= 2 || scanned >= 4 {
            break;
        }
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            })
            | TraceRow::Reveal(_) => continue,
            TraceRow::Intent(ir) => {
                scanned += 1;
                if ir.seat == actor
                    && ir.from_zone.as_deref() == Some("digivolutionCards")
                    && matches!(
                        &ir.intent,
                        AegisIntent::RespondDecision {
                            decision_id,
                            response: AegisDecisionResponse::SelectCards { .. },
                        } if decision_id.starts_with("eff-play-")
                    )
                {
                    consumed_rows[idx] = true;
                    consumed_count += 1;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn auto_resolve_digivolve_cost_choice(
    game: &mut Game,
    trace_rows: &[TraceRow],
    after_row_idx: usize,
    actor: u8,
    memory_before: Option<i32>,
    paid_cost: Option<i32>,
    card_id: Option<&str>,
    rows: &mut Vec<Row>,
    step_counter: &mut u32,
    encoded_actions: &mut u32,
    expanded_plan_steps: &mut u32,
) {
    let mut guard = 0;
    while guard < 4 {
        guard += 1;
        let Some(pending) = &game.pending_selection else {
            break;
        };
        if pending.prompt != "Choose which digivolution cost to pay"
            || game.current_phase != GamePhase::EffectChoice
        {
            break;
        }
        let sel_actor = pending.selecting_player;
        let sel_mask = build_action_mask(game, sel_actor);
        let next_mem = trace_rows[after_row_idx.min(trace_rows.len())..]
            .iter()
            .find_map(|r| match r {
                TraceRow::Intent(ir) => ir.memory_before.map(i32::from),
                _ => None,
            });
        let expected_cost = paid_cost.or_else(|| {
            memory_before
                .zip(next_mem)
                .map(|(b, a)| if actor == 0 { b - a } else { a - b })
        });
        let chosen_pair: Option<(u16, Option<i32>, Option<usize>)> = pending
            .effect_choices
            .as_ref()
            .and_then(|choices| {
                let parse_cost = |label: &str| -> Option<i32> {
                    label
                        .strip_prefix("Burst ")
                        .unwrap_or(label)
                        .strip_prefix("Digivolve for cost ")
                        .and_then(|rest| rest.split_whitespace().next())
                        .and_then(|n| n.parse::<i32>().ok())
                };
                let parse_burst_slot = |label: &str| -> Option<usize> {
                    label
                        .strip_prefix("Burst Digivolve ")
                        .and_then(|rest| rest.split("in slot ").nth(1))
                        .and_then(|rest| rest.split_whitespace().next())
                        .and_then(|n| n.parse::<usize>().ok())
                };
                // If Burst Digivolve returns a Tamer to hand and an upcoming same-seat
                // effect-play plays a card from hand, prefer returning that exact Tamer.
                let upcoming_hand_play_cid = trace_rows[after_row_idx.min(trace_rows.len())..]
                    .iter()
                    .filter_map(|r| match r {
                        TraceRow::Intent(ir)
                            if !matches!(ir.intent, AegisIntent::Ready | AegisIntent::Other) =>
                        {
                            Some(ir)
                        }
                        _ => None,
                    })
                    .take(4)
                    .find_map(|ir| {
                        (ir.seat == sel_actor
                            && ir.from_zone.as_deref() == Some("hand")
                            && matches!(
                                ir.intent,
                                AegisIntent::RespondDecision {
                                    response: AegisDecisionResponse::SelectCards { .. },
                                    ..
                                }
                            ))
                        .then_some(ir.resolved_card_id.as_deref())
                        .flatten()
                    });
                let legal_choices: Vec<_> = choices
                    .iter()
                    .filter(|c| is_legal(&sel_mask, c.action_id))
                    .collect();
                let pick_from = |cands: Vec<&digimon_engine::selection::EffectChoiceEntry>| -> Option<(u16, Option<i32>, Option<usize>)> {
                    if cands.is_empty() {
                        return None;
                    }
                    let chosen = upcoming_hand_play_cid
                        .and_then(|want_cid| {
                            cands.iter().copied().find(|c| {
                                parse_burst_slot(&c.label).is_some_and(|slot| {
                                    game.player(sel_actor)
                                        .battle_area
                                        .get(slot)
                                        .is_some_and(|p| {
                                            source_matches_target(
                                                p.top_card(),
                                                &game.card_data,
                                                want_cid,
                                            )
                                        })
                                })
                            })
                        })
                        .unwrap_or(cands[0]);
                    let burst_slot = parse_burst_slot(&chosen.label);
                    let cost = parse_cost(&chosen.label);
                    // Only emit SelectCountEffect when the chosen cost uniquely identifies
                    // the route (multiple Burst Digivolve slots share cost 0).
                    let unique_cost = burst_slot.is_none()
                        && cost.is_some()
                        && legal_choices
                            .iter()
                            .filter(|c| parse_cost(&c.label) == cost)
                            .count()
                            == 1;
                    Some((
                        chosen.action_id,
                        unique_cost.then_some(cost).flatten(),
                        burst_slot,
                    ))
                };
                if let Some(cost) = expected_cost {
                    let matching: Vec<_> = legal_choices
                        .iter()
                        .copied()
                        .filter(|c| parse_cost(&c.label) == Some(cost))
                        .collect();
                    if let Some(res) = pick_from(matching) {
                        return Some(res);
                    }
                }
                let min_cost = legal_choices
                    .iter()
                    .map(|c| parse_cost(&c.label).unwrap_or(99))
                    .min()?;
                let min_cands: Vec<_> = legal_choices
                    .iter()
                    .copied()
                    .filter(|c| parse_cost(&c.label).unwrap_or(99) == min_cost)
                    .collect();
                pick_from(min_cands)
            })
            .or_else(|| {
                pending
                    .valid_action_ids
                    .iter()
                    .copied()
                    .find(|&id| is_legal(&sel_mask, id))
                    .map(|id| (id, None, None))
            });
        let Some((choice_id, chosen_cost, burst_slot)) = chosen_pair else {
            break;
        };
        let cur_mem = Some(p0_memory(game));
        let phase = format!("{:?}", game.current_phase);
        if let Some(slot) = burst_slot {
            let tamer_cid = game
                .player(sel_actor)
                .battle_area
                .get(slot)
                .map(|p| p.top_card().card_id(&game.card_data).to_string());
            rows.push(Row::Selection(SelectionRow {
                step: *step_counter,
                actor: sel_actor,
                prompt: "SelectPermanentEffect".to_string(),
                phase,
                targets: Some(vec![FrameTarget {
                    player: sel_actor,
                    frame: slot as i32,
                    card_index: None,
                    card_index_source: None,
                }]),
                card_ids: tamer_cid.map(|c| vec![c]),
                card_indexes: None,
                indexes: None,
                count: None,
                candidates: None,
                int_value: None,
                bool_value: None,
                chosen_effect_card: None,
                engine_action: Some(choice_id),
                chosen_effect_name: None,
                unstamped: false,
                cancel: None,
                board_p0: None,
                board_p1: None,
                memory: cur_mem,
                mechanic: Some("burst".to_string()),
                zone: None,
            }));
            *step_counter += 1;
            *encoded_actions += 1;
        } else if chosen_cost.is_some() {
            rows.push(Row::Selection(SelectionRow {
                step: *step_counter,
                actor: sel_actor,
                prompt: "SelectCountEffect".to_string(),
                phase,
                targets: None,
                card_ids: card_id.map(|c| vec![c.to_string()]),
                card_indexes: None,
                indexes: None,
                count: chosen_cost,
                candidates: None,
                int_value: None,
                bool_value: None,
                chosen_effect_card: None,
                engine_action: Some(choice_id),
                chosen_effect_name: None,
                unstamped: false,
                cancel: None,
                board_p0: None,
                board_p1: None,
                memory: cur_mem,
                mechanic: None,
                zone: None,
            }));
            *step_counter += 1;
            *encoded_actions += 1;
        } else {
            emit_resolved_step(
                game,
                rows,
                step_counter,
                encoded_actions,
                sel_actor,
                choice_id,
                phase,
                "aegis_converter_plan",
                true,
                cur_mem,
                card_id.map(str::to_string),
            );
        }
        *expanded_plan_steps += 1;
        let _ = game.decode_action(choice_id, sel_actor);
    }
}

fn p0_memory(game: &Game) -> i32 {
    if game.turn_player() == 1 {
        -i32::from(game.memory)
    } else {
        i32::from(game.memory)
    }
}

fn is_legal(mask: &[f32], action_id: u16) -> bool {
    mask.get(action_id as usize).copied().unwrap_or(0.0) > 0.5
}

fn find_hand_index(game: &Game, actor: u8, card_id: &str) -> Option<u16> {
    game.player(actor)
        .hand
        .iter()
        .position(|c| c.card_id(&game.card_data) == card_id)
        .map(|i| i as u16)
}

fn find_field_slot(game: &Game, player_id: u8, card_id: &str) -> Option<u16> {
    game.player(player_id)
        .battle_area
        .iter()
        .position(|p| source_matches_target(p.top_card(), &game.card_data, card_id))
        .map(|i| i as u16)
}

fn find_field_slot_for_perm(
    game: &Game,
    entities: &EntityMap,
    player_id: u8,
    perm_id: &str,
    card_id: &str,
) -> Option<u16> {
    if let Some(slot) = entities.slot_for_permanent(game, player_id, perm_id, Some(card_id)) {
        return Some(slot);
    }
    let battle = &game.player(player_id).battle_area;
    // Prefer a matching top-card permanent not already bound to a different Aegis permanentId.
    if let Some(pos) = battle.iter().position(|p| {
        source_matches_target(p.top_card(), &game.card_data, card_id)
            && !entities.slot_bound_to_other(p, player_id, perm_id)
    }) {
        return Some(pos as u16);
    }
    find_field_slot(game, player_id, card_id)
}

fn record_pre_action_permanent_binding(
    game: &Game,
    row: &TraceIntentRow,
    action_id: u16,
    entities: &mut EntityMap,
) {
    let Some(pending) = &game.pending_selection else {
        return;
    };
    let AegisIntent::RespondDecision {
        response: AegisDecisionResponse::ChooseTargets { instance_ids },
        ..
    } = &row.intent
    else {
        return;
    };
    if instance_ids.len() != 1 {
        return;
    }
    let perm_id = &instance_ids[0];
    let Some(cid) = entities.card_id_for(perm_id).map(str::to_string) else {
        return;
    };
    let sel_actor = pending.selecting_player;
    let opp = game.next_clockwise(sel_actor);
    let target: Option<(u8, usize)> = match pending.kind {
        SelectionKind::OwnField if (100..114).contains(&action_id) => Some((
            pending.zone_owner.unwrap_or(sel_actor),
            (action_id - 100) as usize,
        )),
        SelectionKind::OppField if (100..114).contains(&action_id) => Some((
            pending.zone_owner.unwrap_or(opp),
            (action_id - 100) as usize,
        )),
        SelectionKind::AnyField if (ATTACK_START..ATTACK_END).contains(&action_id) => {
            let (p_owner, slot) = decode_attack(action_id);
            (p_owner < 2).then_some((p_owner as u8, slot as usize))
        }
        _ => None,
    };
    if let Some((owner, slot)) = target {
        if let Some(perm) = game.player(owner).battle_area.get(slot) {
            if source_matches_target(perm.top_card(), &game.card_data, &cid) {
                entities.bind_permanent(perm_id, owner, perm);
            }
        }
    }
}

fn record_permanent_binding(
    game: &Game,
    actor: u8,
    row: &TraceIntentRow,
    action_id: u16,
    entities: &mut EntityMap,
) {
    match &row.intent {
        AegisIntent::MoveFromBreeding { permanent_id } => {
            if let Some(perm) = game.player(actor).battle_area.last() {
                entities.bind_permanent(permanent_id, actor, perm);
            }
        }
        AegisIntent::Digivolve { permanent_id, .. } => {
            // Decode digivolve target slot: action_id = 400 + hand_idx * 15 + slot
            if (400..1000).contains(&action_id) {
                let slot = ((action_id - 400) % 15) as usize;
                if slot == 14 {
                    if let Some(perm) = game.player(actor).breeding_area.as_ref() {
                        entities.bind_permanent(permanent_id, actor, perm);
                    }
                } else if let Some(perm) = game.player(actor).battle_area.get(slot) {
                    entities.bind_permanent(permanent_id, actor, perm);
                }
            }
        }
        AegisIntent::Attack {
            attacker_permanent_id,
            target,
            ..
        } => {
            if let Some(atk_card) = entities.card_id_for(attacker_permanent_id) {
                if let Some(slot) =
                    find_field_slot_for_perm(game, entities, actor, attacker_permanent_id, atk_card)
                {
                    if let Some(perm) = game.player(actor).battle_area.get(slot as usize) {
                        entities.bind_permanent(attacker_permanent_id, actor, perm);
                    }
                }
            }
            if let AegisAttackTarget::Permanent { permanent_id } = target {
                let opp = 1 - actor;
                if let Some(def_card) = entities.card_id_for(permanent_id) {
                    if let Some(slot) =
                        find_field_slot_for_perm(game, entities, opp, permanent_id, def_card)
                    {
                        if let Some(perm) = game.player(opp).battle_area.get(slot as usize) {
                            entities.bind_permanent(permanent_id, opp, perm);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn card_on_any_field(game: &Game, card_id: &str) -> bool {
    (0..2u8).any(|pid| {
        let p = game.player(pid);
        p.battle_area
            .iter()
            .any(|perm| source_matches_target(perm.top_card(), &game.card_data, card_id))
            || p.breeding_area
                .as_ref()
                .is_some_and(|perm| source_matches_target(perm.top_card(), &game.card_data, card_id))
    })
}

fn pending_source_card_matches(
    game: &Game,
    pending: &digimon_engine::selection::PendingSelection,
    card_id: &str,
) -> bool {
    game.card_data_for_handle(pending.source_card)
        .is_some_and(|cd| card_matches_target(cd, card_id))
}

/// True if `handle` sits inside the stack (`card_sources` or `linked_cards`) of
/// any on-field permanent (battle area or breeding area) whose top card matches
/// `target_id`. Aegis labels inherited keyword triggers (e.g. `<Raid>` from an
/// inherited source) with the permanent's top card, whereas the Rust engine
/// tags the trigger and its follow-up selection with the inherited source's
/// `CardHandle`.
fn handle_host_top_card_matches(
    game: &Game,
    handle: digimon_engine::card_source::CardHandle,
    target_id: &str,
) -> bool {
    let target_idx = handle.0;
    for player in &game.players {
        for perm in &player.battle_area {
            let in_stack = perm.card_sources.iter().any(|c| c.card_index == target_idx)
                || perm.linked_cards.iter().any(|c| c.card_index == target_idx);
            if in_stack {
                return source_matches_target(perm.top_card(), &game.card_data, target_id);
            }
        }
        if let Some(breeding) = &player.breeding_area {
            let in_stack = breeding
                .card_sources
                .iter()
                .any(|c| c.card_index == target_idx)
                || breeding
                    .linked_cards
                    .iter()
                    .any(|c| c.card_index == target_idx);
            if in_stack {
                return source_matches_target(breeding.top_card(), &game.card_data, target_id);
            }
        }
    }
    false
}

fn card_handle_matches_target_or_host(
    game: &Game,
    handle: digimon_engine::card_source::CardHandle,
    target_id: &str,
) -> bool {
    game.card_data_for_handle(handle)
        .is_some_and(|cd| card_matches_target(cd, target_id))
        || handle_host_top_card_matches(game, handle, target_id)
}

fn upcoming_row_accepts_replacement(
    game: &Game,
    pending: &digimon_engine::selection::PendingSelection,
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    entities: &EntityMap,
    max_scan: usize,
) -> bool {
    let sel_actor = pending.selecting_player;
    let mut seen = 0;
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        if seen >= max_scan {
            break;
        }
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            })
            | TraceRow::Reveal(_) => continue,
            TraceRow::Intent(ir) => {
                seen += 1;
                if matches!(ir.intent, AegisIntent::EndPhase { .. }) && ir.seat != sel_actor {
                    // After turn rotation into sel_actor's Start-of-Turn TriggerOrder, the
                    // previous turn player's trailing EndPhase sits right before sel_actor's
                    // trigger decision; skip past it rather than treating it as a boundary.
                    continue;
                }
                if matches!(
                    ir.intent,
                    AegisIntent::EndPhase { .. }
                        | AegisIntent::HatchEgg
                        | AegisIntent::MoveFromBreeding { .. }
                        | AegisIntent::PlayCard { .. }
                        | AegisIntent::Digivolve { .. }
                        | AegisIntent::DnaDigivolve { .. }
                        | AegisIntent::Attack { .. }
                        | AegisIntent::Surrender
                ) {
                    break;
                }
                if ir.seat != sel_actor {
                    continue;
                }
                match &ir.intent {
                    AegisIntent::RespondDecision {
                        decision_id,
                        response: AegisDecisionResponse::Optional { accept: true },
                    } => {
                        let is_replacement_accept = decision_id.starts_with("replacement/")
                            && pending.prompt.starts_with("May accept replacement:");
                        let matches_source = is_replacement_accept
                            || ir
                                .resolved_card_id
                                .as_deref()
                                .is_none_or(|cid| pending_source_card_matches(game, pending, cid));
                        if matches_source {
                            return true;
                        }
                    }
                    AegisIntent::RespondDecision {
                        response: AegisDecisionResponse::OrderTriggers { order, .. },
                        ..
                    } => {
                        if order.first().is_some_and(|k| {
                            entities
                                .card_id_for(k)
                                .is_some_and(|cid| pending_source_card_matches(game, pending, cid))
                        }) {
                            return true;
                        }
                    }
                    AegisIntent::RespondEvade { accept: true, .. }
                    | AegisIntent::RespondBarrier { accept: true, .. } => {
                        return true;
                    }
                    _ => {}
                }
            }
            _ => break,
        }
    }
    false
}

fn next_intent_is_order_triggers(
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    actor: u8,
) -> bool {
    for idx in start_idx..trace_rows.len().min(start_idx + 4) {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            })
            | TraceRow::Reveal(_) => continue,
            TraceRow::Intent(ir) => {
                return ir.seat == actor
                    && matches!(
                        ir.intent,
                        AegisIntent::RespondDecision {
                            response: AegisDecisionResponse::OrderTriggers { .. },
                            ..
                        }
                    );
            }
            _ => return false,
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn upcoming_row_matches_trigger_order(
    game: &Game,
    pending: &digimon_engine::selection::PendingSelection,
    sel_mask: &[f32],
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    entities: &EntityMap,
    max_scan: usize,
) -> bool {
    let sel_actor = pending.selecting_player;
    let mut seen = 0;
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        if seen >= max_scan {
            break;
        }
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            })
            | TraceRow::Reveal(_) => continue,
            TraceRow::Intent(ir) => {
                seen += 1;
                if matches!(ir.intent, AegisIntent::EndPhase { .. }) && ir.seat != sel_actor {
                    // After turn rotation into sel_actor's Start-of-Turn TriggerOrder, the
                    // previous turn player's trailing EndPhase sits right before sel_actor's
                    // trigger decision; skip past it rather than treating it as a boundary.
                    continue;
                }
                if matches!(
                    ir.intent,
                    AegisIntent::EndPhase { .. }
                        | AegisIntent::HatchEgg
                        | AegisIntent::MoveFromBreeding { .. }
                        | AegisIntent::PlayCard { .. }
                        | AegisIntent::Digivolve { .. }
                        | AegisIntent::DnaDigivolve { .. }
                        | AegisIntent::Attack { .. }
                        | AegisIntent::Surrender
                ) {
                    break;
                }
                if ir.seat != sel_actor {
                    continue;
                }
                match &ir.intent {
                    AegisIntent::RespondDecision {
                        response: AegisDecisionResponse::Optional { accept: true },
                        ..
                    } => {
                        if resolve_optional_prompt(
                            game,
                            sel_mask,
                            true,
                            ir.resolved_card_id.as_deref(),
                        )
                        .is_ok()
                        {
                            return true;
                        }
                    }
                    AegisIntent::RespondDecision {
                        response: AegisDecisionResponse::OrderTriggers { .. },
                        ..
                    } => {
                        let mut probe_entities = entities.clone();
                        probe_entities.absorb(ir);
                        if resolve_intent_action(
                            game,
                            sel_mask,
                            sel_actor,
                            ir,
                            &probe_entities,
                            &mut VecDeque::new(),
                        )
                        .is_ok()
                        {
                            return true;
                        }
                    }
                    AegisIntent::RespondEvade { accept: true, .. }
                    | AegisIntent::RespondBarrier { accept: true, .. } => {
                        return true;
                    }
                    _ => {}
                }
            }
            _ => break,
        }
    }
    false
}

fn upcoming_row_is_attack(
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    sel_actor: u8,
    max_scan: usize,
) -> bool {
    let mut seen = 0;
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        if seen >= max_scan {
            break;
        }
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            })
            | TraceRow::Reveal(_) => continue,
            TraceRow::Intent(ir) => {
                seen += 1;
                if ir.seat == sel_actor && matches!(ir.intent, AegisIntent::Attack { .. }) {
                    return true;
                }
                if matches!(
                    ir.intent,
                    AegisIntent::EndPhase { .. }
                        | AegisIntent::HatchEgg
                        | AegisIntent::MoveFromBreeding { .. }
                        | AegisIntent::PlayCard { .. }
                        | AegisIntent::Digivolve { .. }
                        | AegisIntent::DnaDigivolve { .. }
                        | AegisIntent::Surrender
                ) {
                    break;
                }
            }
            _ => break,
        }
    }
    false
}

fn upcoming_row_is_order_cards(
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    sel_actor: u8,
    max_scan: usize,
) -> bool {
    let mut seen = 0;
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        if seen >= max_scan {
            break;
        }
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            })
            | TraceRow::Reveal(_) => continue,
            TraceRow::Intent(ir) => {
                seen += 1;
                if ir.seat == sel_actor
                    && matches!(
                        ir.intent,
                        AegisIntent::RespondDecision {
                            response: AegisDecisionResponse::OrderCards { .. },
                            ..
                        }
                    )
                {
                    return true;
                }
                if matches!(
                    ir.intent,
                    AegisIntent::EndPhase { .. }
                        | AegisIntent::HatchEgg
                        | AegisIntent::MoveFromBreeding { .. }
                        | AegisIntent::PlayCard { .. }
                        | AegisIntent::Digivolve { .. }
                        | AegisIntent::DnaDigivolve { .. }
                        | AegisIntent::Attack { .. }
                        | AegisIntent::Surrender
                ) {
                    break;
                }
            }
            _ => break,
        }
    }
    false
}

fn next_intent_is_order_cards(
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    actor: u8,
) -> bool {
    for idx in start_idx..trace_rows.len().min(start_idx + 4) {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            })
            | TraceRow::Reveal(_) => continue,
            TraceRow::Intent(ir) => {
                return ir.seat == actor
                    && matches!(
                        ir.intent,
                        AegisIntent::RespondDecision {
                            response: AegisDecisionResponse::OrderCards { .. },
                            ..
                        }
                    );
            }
            _ => return false,
        }
    }
    false
}

fn preferred_own_field_slot_for_next_attack(
    game: &Game,
    mask: &[f32],
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    actor: u8,
    entities: &EntityMap,
) -> Option<u16> {
    let pending = game.pending_selection.as_ref()?;
    if !matches!(pending.kind, SelectionKind::OwnField) || pending.selecting_player != actor {
        return None;
    }
    let mut scanned_intents = 0usize;
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            })
            | TraceRow::Reveal(_) => continue,
            TraceRow::Intent(ir) => {
                if scanned_intents >= 10 {
                    break;
                }
                scanned_intents += 1;
                if ir.seat != actor {
                    return None;
                }
                if let AegisIntent::Attack {
                    attacker_permanent_id,
                    ..
                } = &ir.intent
                {
                    let cur_card = entities
                        .card_id_for(attacker_permanent_id)
                        .or(ir.resolved_card_id.as_deref())?;
                    let slot = find_field_slot_for_perm(
                        game,
                        entities,
                        actor,
                        attacker_permanent_id,
                        cur_card,
                    )
                    .filter(|&s| is_legal(mask, 100 + s))
                    .or_else(|| {
                        ir.resolved_card_id.as_deref().and_then(|atk_card| {
                            find_field_slot_for_perm(
                                game,
                                entities,
                                actor,
                                attacker_permanent_id,
                                atk_card,
                            )
                            .filter(|&s| is_legal(mask, 100 + s))
                        })
                    })
                    .or_else(|| {
                        let atk_card = ir.resolved_card_id.as_deref().unwrap_or(cur_card);
                        game.player(actor)
                            .battle_area
                            .iter()
                            .enumerate()
                            .find_map(|(i, p)| {
                                let s = i as u16;
                                (p.top_card().card_id(&game.card_data) == atk_card
                                    && is_legal(mask, 100 + s))
                                .then_some(s)
                            })
                    })?;
                    return Some(100 + slot);
                }
                if matches!(
                    ir.intent,
                    AegisIntent::RespondDecision { .. }
                ) {
                    continue;
                }
                return None;
            }
            _ => return None,
        }
    }
    None
}

fn next_intent_is_select_cards(
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    actor: u8,
) -> bool {
    let mut seen = 0;
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        if seen >= 6 {
            break;
        }
        seen += 1;
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            })
            | TraceRow::Reveal(_) => continue,
            TraceRow::Intent(ir)
                if ir.seat == actor
                    && (matches!(
                        &ir.intent,
                        AegisIntent::RespondDecision {
                            response: AegisDecisionResponse::Optional { accept: true },
                            ..
                        }
                    ) || matches!(
                        &ir.intent,
                        AegisIntent::RespondDecision {
                            decision_id,
                            response: AegisDecisionResponse::ChooseTargets { .. },
                        } if decision_id.starts_with("prot-tgt-")
                    )) =>
            {
                continue;
            }
            TraceRow::Intent(ir) => {
                return ir.seat == actor
                    && matches!(
                        ir.intent,
                        AegisIntent::RespondDecision {
                            response: AegisDecisionResponse::SelectCards { .. },
                            ..
                        }
                    );
            }
            _ => return false,
        }
    }
    false
}

fn next_intent_is_choose_targets(
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    actor: u8,
) -> bool {
    let mut seen = 0;
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        if seen >= 4 {
            break;
        }
        seen += 1;
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            })
            | TraceRow::Reveal(_) => continue,
            TraceRow::Intent(ir) => {
                return ir.seat == actor
                    && matches!(
                        ir.intent,
                        AegisIntent::RespondDecision {
                            response: AegisDecisionResponse::ChooseTargets { .. },
                            ..
                        }
                    );
            }
            _ => return false,
        }
    }
    false
}

fn next_intent_is_top_level(
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
) -> bool {
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            })
            | TraceRow::Reveal(_) => continue,
            TraceRow::Intent(ir) => {
                return matches!(
                    ir.intent,
                    AegisIntent::EndPhase { .. }
                        | AegisIntent::HatchEgg
                        | AegisIntent::MoveFromBreeding { .. }
                        | AegisIntent::PlayCard { .. }
                        | AegisIntent::Digivolve { .. }
                        | AegisIntent::DnaDigivolve { .. }
                        | AegisIntent::Attack { .. }
                        | AegisIntent::Surrender
                );
            }
            _ => return false,
        }
    }
    false
}

fn count_choice_declared(entry: &digimon_engine::selection::EffectChoiceEntry) -> Option<u64> {
    match entry.count_choice?.operation {
        digimon_engine::count_choice::CountChoiceOperation::Commit(v) => Some(v.declared),
        _ => None,
    }
}

fn pick_count_choice_for_intent(
    pending: &digimon_engine::selection::PendingSelection,
    sel_mask: &[f32],
    intent_row: &TraceIntentRow,
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    cur_row_idx: usize,
) -> Option<u16> {
    let choices = pending.effect_choices.as_ref()?;
    let mut target_count = intent_row.de_digivolve_count;
    if target_count.is_none() && cur_row_idx > 0 {
        for idx in (cur_row_idx.saturating_sub(2)..cur_row_idx).rev() {
            if let Some(TraceRow::Intent(pr)) = trace_rows.get(idx) {
                if pr.seat == pending.selecting_player && pr.de_digivolve_count.is_some() {
                    target_count = pr.de_digivolve_count;
                    break;
                }
            }
        }
    }
    if target_count.is_none() {
        let mut scanned = 0;
        for idx in (cur_row_idx + 1)..trace_rows.len() {
            if consumed_rows.get(idx).copied().unwrap_or(false) {
                continue;
            }
            if scanned >= 2 {
                break;
            }
            scanned += 1;
            if let TraceRow::Intent(nr) = &trace_rows[idx] {
                if nr.seat == pending.selecting_player && nr.de_digivolve_count.is_some() {
                    target_count = nr.de_digivolve_count;
                    break;
                }
            }
        }
    }
    if let Some(want) = target_count {
        if let Some(matched) = choices.iter().find(|c| {
            c.action_id != PASS
                && is_legal(sel_mask, c.action_id)
                && count_choice_declared(c) == Some(u64::from(want))
        }) {
            return Some(matched.action_id);
        }
    }
    choices
        .iter()
        .filter(|c| {
            c.action_id != PASS
                && is_legal(sel_mask, c.action_id)
                && count_choice_declared(c).is_some()
        })
        .max_by_key(|c| count_choice_declared(c).unwrap_or(0))
        .map(|c| c.action_id)
}

fn is_decline_choice_label(label: &str) -> bool {
    let lbl = label.trim().to_ascii_lowercase();
    lbl == "no" || lbl.contains("don't") || lbl.contains("decline") || lbl.contains("do not")
}

fn find_decline_effect_choice(
    pending: &digimon_engine::selection::PendingSelection,
    mask: &[f32],
) -> Option<u16> {
    pending.effect_choices.as_ref().and_then(|cs| {
        cs.iter()
            .find(|c| is_legal(mask, c.action_id) && is_decline_choice_label(&c.label))
            .map(|c| c.action_id)
    })
}

fn parse_ir_effect_ordinal(decision_id: &str) -> Option<usize> {
    let (_, rest) = decision_id.rsplit_once("/ir-")?;
    let (_, ord_str) = rest.rsplit_once('-')?;
    ord_str.parse::<usize>().ok()
}

fn upcoming_trigger_ordinal_for_card(
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    actor: u8,
    card_id: &str,
) -> Option<usize> {
    let mut seen = 0;
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            })
            | TraceRow::Reveal(_) => continue,
            TraceRow::Intent(ir) => {
                if seen >= 4 {
                    break;
                }
                seen += 1;
                if matches!(
                    ir.intent,
                    AegisIntent::EndPhase { .. }
                        | AegisIntent::HatchEgg
                        | AegisIntent::MoveFromBreeding { .. }
                        | AegisIntent::PlayCard { .. }
                        | AegisIntent::Digivolve { .. }
                        | AegisIntent::DnaDigivolve { .. }
                        | AegisIntent::Attack { .. }
                        | AegisIntent::Surrender
                ) {
                    break;
                }
                if ir.seat != actor {
                    continue;
                }
                if let AegisIntent::RespondDecision { decision_id, .. } = &ir.intent {
                    if ir.resolved_card_id.as_deref() == Some(card_id) {
                        // Stop at the first same-card decision row: if it uses a non-`/ir-*`
                        // decisionId (e.g. `LM-067/LM-067/reveal-six`), return None instead of
                        // skipping past it and stealing a later trigger's `/ir-*-1` ordinal.
                        return parse_ir_effect_ordinal(decision_id);
                    }
                }
            }
            _ => break,
        }
    }
    None
}

fn upcoming_trigger_keyword_for_card(
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    actor: u8,
    card_id: &str,
) -> Option<String> {
    let mut seen = 0;
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        if seen >= 6 {
            break;
        }
        seen += 1;
        match &trace_rows[idx] {
            TraceRow::Reveal(_) => continue,
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            }) => continue,
            TraceRow::Intent(ir) => {
                if matches!(
                    ir.intent,
                    AegisIntent::PlayCard { .. }
                        | AegisIntent::Digivolve { .. }
                        | AegisIntent::Attack { .. }
                        | AegisIntent::HatchEgg
                        | AegisIntent::MoveFromBreeding { .. }
                        | AegisIntent::EndPhase { .. }
                        | AegisIntent::Surrender
                ) {
                    break;
                }
                if ir.seat != actor {
                    continue;
                }
                if let AegisIntent::RespondDecision { decision_id, .. } = &ir.intent {
                    let card_matches = ir.resolved_card_id.as_deref() == Some(card_id)
                        || ir.resolved_card_id.is_none();
                    if card_matches {
                        if let Some(pos) = decision_id.find("/keyword/") {
                            let rest = &decision_id[pos + "/keyword/".len()..];
                            let kw = rest.split('/').next().unwrap_or("").trim();
                            if !kw.is_empty() {
                                return Some(kw.to_ascii_lowercase());
                            }
                        }
                        if ir.resolved_card_id.as_deref() == Some(card_id) {
                            return None;
                        }
                    }
                }
            }
            _ => break,
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn resolve_order_triggers_with_lookahead(
    game: &Game,
    mask: &[f32],
    actor: u8,
    order: &[String],
    optional_answers: &HashMap<String, bool>,
    entities: &EntityMap,
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    next_row_idx: usize,
    plan_queue: &mut VecDeque<PendingPlanStep>,
) -> Result<u16, String> {
    if order.is_empty() {
        return Err("orderTriggers response has empty order".to_string());
    }
    // If an optional TriggerOrder is followed immediately by a top-level action
    // (PlayCard/Digivolve/Attack/EndPhase) with zero follow-up decision rows, the
    // player declined all optional triggers in this window — PASS without paying
    // any trigger's activation cost (e.g. suspending a Tamer).
    if let Some(pending) = &game.pending_selection {
        if matches!(pending.kind, SelectionKind::TriggerOrder)
            && pending.is_optional
            && is_legal(mask, PASS)
            && next_intent_is_top_level(trace_rows, consumed_rows, next_row_idx)
        {
            return Ok(PASS);
        }
    }
    if !order_triggers_matches_optional_pending(game, mask, order, entities) {
        return Err("orderTriggers entries do not match any optional TriggerOrder choice".to_string());
    }
    // If Aegis emitted `order` in pool/display order (e.g. `["BT24-018", "BT21-025"]`)
    // while the immediately following decision row resolves `order[k]` (`k > 0`) AND
    // `order[0]` is explicitly accepted later in the same chain (proving `order[0]` was
    // neither declined nor auto-resolved first), honor the actual trace resolution order.
    let mut pick_idx = 0usize;
    if order.len() >= 2 {
        let first_cid_opt = entities.card_id_for(&order[0]);
        let next_same_seat = trace_rows
            .get(next_row_idx.min(trace_rows.len())..)
            .unwrap_or(&[])
            .iter()
            .enumerate()
            .find_map(|(off, tr)| {
                let abs_idx = next_row_idx + off;
                if consumed_rows.get(abs_idx).copied().unwrap_or(false) {
                    return None;
                }
                match tr {
                    TraceRow::Intent(TraceIntentRow {
                        intent: AegisIntent::Ready | AegisIntent::Other,
                        ..
                    })
                    | TraceRow::Reveal(_) => None,
                    TraceRow::Intent(ir) => Some((abs_idx, ir)),
                    _ => None,
                }
            });
        if let Some((first_follow_idx, follow_ir)) = next_same_seat {
            if follow_ir.seat == actor {
                if let (
                    AegisIntent::RespondDecision {
                        response: AegisDecisionResponse::Optional { accept: true },
                        ..
                    },
                    Some(follow_cid),
                    Some(first_cid),
                ) = (
                    &follow_ir.intent,
                    follow_ir.resolved_card_id.as_deref(),
                    first_cid_opt,
                ) {
                    if follow_cid != first_cid {
                        let matching_later_idx = order.iter().enumerate().skip(1).find_map(|(i, k)| {
                            let k_cid = entities.card_id_for(k)?;
                            if k_cid != follow_cid {
                                return None;
                            }
                            let legal_in_pending = game.pending_selection.as_ref().is_some_and(|p| {
                                p.effect_choices.as_ref().is_some_and(|cs| {
                                    cs.iter().any(|c| {
                                        c.action_id != PASS
                                            && is_legal(mask, c.action_id)
                                            && c.source_card.is_some_and(|h| {
                                                card_handle_matches_target_or_host(game, h, k_cid)
                                            })
                                    })
                                })
                            });
                            legal_in_pending.then_some(i)
                        });
                        if let Some(k_idx) = matching_later_idx {
                            let mut seen = 0usize;
                            let mut first_accepted_later = false;
                            for idx in (first_follow_idx + 1)..trace_rows.len() {
                                if consumed_rows.get(idx).copied().unwrap_or(false) {
                                    continue;
                                }
                                match &trace_rows[idx] {
                                    TraceRow::Intent(TraceIntentRow {
                                        intent: AegisIntent::Ready | AegisIntent::Other,
                                        ..
                                    })
                                    | TraceRow::Reveal(_) => continue,
                                    TraceRow::Intent(ir) => {
                                        seen += 1;
                                        if seen > 24 {
                                            break;
                                        }
                                        if matches!(
                                            ir.intent,
                                            AegisIntent::EndPhase { .. }
                                                | AegisIntent::HatchEgg
                                                | AegisIntent::MoveFromBreeding { .. }
                                                | AegisIntent::PlayCard { .. }
                                                | AegisIntent::Digivolve { .. }
                                                | AegisIntent::DnaDigivolve { .. }
                                                | AegisIntent::Attack { .. }
                                                | AegisIntent::Surrender
                                        ) {
                                            break;
                                        }
                                        if ir.seat == actor
                                            && matches!(
                                                ir.intent,
                                                AegisIntent::RespondDecision {
                                                    response:
                                                        AegisDecisionResponse::Optional {
                                                            accept: true
                                                        },
                                                    ..
                                                }
                                            )
                                            && ir.resolved_card_id.as_deref() == Some(first_cid)
                                        {
                                            first_accepted_later = true;
                                            break;
                                        }
                                    }
                                    _ => break,
                                }
                            }
                            if first_accepted_later {
                                pick_idx = k_idx;
                            }
                        }
                    }
                }
            }
        }
    }
    let first = &order[pick_idx];
    let first_cid = entities.card_id_for(first);
    let preferred_ordinal = first_cid.and_then(|cid| {
        upcoming_trigger_ordinal_for_card(trace_rows, consumed_rows, next_row_idx, actor, cid)
    });
    let preferred_keyword = first_cid.and_then(|cid| {
        upcoming_trigger_keyword_for_card(trace_rows, consumed_rows, next_row_idx, actor, cid)
    });
    let chosen = match_trigger_choice(
        game,
        mask,
        first,
        first_cid,
        false,
        preferred_ordinal,
        preferred_keyword.as_deref(),
    )?;
    if let Some(&preset) = optional_answers.get(first) {
        plan_queue.push_back(PendingPlanStep::OptionalAnswer(preset));
    }
    for (idx, key) in order.iter().enumerate() {
        if idx == pick_idx {
            continue;
        }
        plan_queue.push_back(PendingPlanStep::TriggerKey {
            trigger_key: key.clone(),
            card_id_hint: entities.card_id_for(key).map(str::to_string),
            optional_preset: optional_answers.get(key).copied(),
        });
    }
    Ok(chosen)
}

fn next_intent_is_modal_followup(
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    actor: u8,
) -> bool {
    for idx in start_idx..trace_rows.len().min(start_idx + 4) {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            })
            | TraceRow::Reveal(_) => continue,
            TraceRow::Intent(ir) => {
                return ir.seat == actor
                    && matches!(
                        ir.intent,
                        AegisIntent::RespondDecision {
                            response: AegisDecisionResponse::SelectCards { .. }
                                | AegisDecisionResponse::ChooseTargets { .. }
                                | AegisDecisionResponse::ChooseOption { .. },
                            ..
                        }
                    );
            }
            _ => return false,
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn next_immediate_row_is_matching_target(
    game: &Game,
    sel_mask: &[f32],
    sel_actor: u8,
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    entities: &EntityMap,
) -> bool {
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            })
            | TraceRow::Reveal(_) => continue,
            TraceRow::Intent(cand) => {
                if cand.seat != sel_actor {
                    return false;
                }
                if !matches!(
                    &cand.intent,
                    AegisIntent::RespondDecision {
                        response: AegisDecisionResponse::ChooseTargets { .. },
                        ..
                    }
                ) {
                    return false;
                }
                let mut probe_entities = entities.clone();
                probe_entities.absorb(cand);
                return resolve_intent_action(
                    game,
                    sel_mask,
                    sel_actor,
                    cand,
                    &probe_entities,
                    &mut VecDeque::new(),
                )
                .is_ok();
            }
            _ => return false,
        }
    }
    false
}

fn upcoming_row_matches_pending(
    game: &Game,
    sel_mask: &[f32],
    sel_actor: u8,
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    entities: &EntityMap,
    max_scan: usize,
) -> bool {
    let mut seen = 0;
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        if seen >= max_scan {
            break;
        }
        seen += 1;
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            }) => continue,
            TraceRow::Intent(cand @ TraceIntentRow {
                intent:
                    AegisIntent::RespondDecision {
                        response: AegisDecisionResponse::Optional { accept: true },
                        ..
                    },
                ..
            }) => {
                if cand.seat == sel_actor
                    && game.pending_selection.as_ref().is_some_and(|p| {
                        matches!(p.kind, SelectionKind::EffectChoice | SelectionKind::Replacement)
                            && cand
                                .resolved_card_id
                                .as_deref()
                                .is_some_and(|cid| pending_source_card_matches(game, p, cid))
                    })
                {
                    return true;
                }
                continue;
            }
            TraceRow::Intent(cand)
                if matches!(
                    cand.intent,
                    AegisIntent::RespondDecision {
                        response: AegisDecisionResponse::SelectCards { .. }
                            | AegisDecisionResponse::ChooseTargets { .. }
                            | AegisDecisionResponse::ChooseOption { .. }
                            | AegisDecisionResponse::OrderCards { .. }
                            | AegisDecisionResponse::OrderTriggers { .. },
                        ..
                    } | AegisIntent::Attack { .. }
                        | AegisIntent::RespondAlliance { .. }
                        | AegisIntent::RespondCounter { .. }
                ) =>
            {
                if cand.seat != sel_actor {
                    // Interleaved opponent replacement/trigger decisions may precede
                    // the selecting player's own target/card row in frame order.
                    continue;
                }
                let mut probe_entities = entities.clone();
                probe_entities.absorb(cand);
                if resolve_intent_action(
                    game,
                    sel_mask,
                    sel_actor,
                    cand,
                    &probe_entities,
                    &mut VecDeque::new(),
                )
                .is_ok()
                {
                    return true;
                }
                // `prot-tgt-*`, `del-*`, and `arts-evo-*` may appear in Aegis right before
                // a hand/field selection whose concrete choice executes first in the engine;
                // keep scanning so we don't falsely treat the prompt as unanswered.
                if matches!(
                    &cand.intent,
                    AegisIntent::RespondDecision { decision_id, .. }
                        if decision_id.starts_with("prot-tgt-")
                            || decision_id.starts_with("del-")
                            || decision_id.starts_with("arts-evo-")
                ) {
                    continue;
                }
                return false;
            }
            TraceRow::Reveal(_) => continue,
            _ => break,
        }
    }
    false
}

fn card_exists_in_labeled_zone(
    game: &Game,
    sel_actor: u8,
    source_permanent: Option<digimon_engine::permanent::PermanentHandle>,
    label_lower: &str,
    target_cid: &str,
) -> Option<bool> {
    if label_lower.contains("hand") {
        return Some(
            game.player(sel_actor)
                .hand
                .iter()
                .any(|c| source_matches_target(c, &game.card_data, target_cid)),
        );
    }
    if label_lower.contains("source") || label_lower.contains("digivolution") {
        let in_source_perm = source_permanent
            .and_then(|h| game.player(h.player).battle_area.get(h.index as usize))
            .is_some_and(|perm| {
                let len = perm.card_sources.len();
                let sources = if len > 1 {
                    &perm.card_sources[..len - 1]
                } else {
                    &perm.card_sources[..]
                };
                sources
                    .iter()
                    .any(|c| source_matches_target(c, &game.card_data, target_cid))
            });
        if in_source_perm {
            return Some(true);
        }
        let in_any_own_sources = game.player(sel_actor).battle_area.iter().any(|perm| {
            let len = perm.card_sources.len();
            len > 1
                && perm.card_sources[..len - 1]
                    .iter()
                    .any(|c| source_matches_target(c, &game.card_data, target_cid))
        });
        return Some(in_any_own_sources);
    }
    if label_lower.contains("trash") {
        return Some(
            game.player(sel_actor)
                .trash
                .iter()
                .any(|c| source_matches_target(c, &game.card_data, target_cid)),
        );
    }
    if label_lower.contains("security") {
        return Some(
            game.player(sel_actor)
                .security
                .iter()
                .any(|c| source_matches_target(c, &game.card_data, target_cid)),
        );
    }
    if label_lower.contains("breeding") {
        return Some(
            game.player(sel_actor)
                .breeding_area
                .as_ref()
                .is_some_and(|p| source_matches_target(p.top_card(), &game.card_data, target_cid)),
        );
    }
    None
}

fn match_effect_choice_by_card_ids(
    game: &Game,
    pending: &digimon_engine::selection::PendingSelection,
    mask: &[f32],
    card_ids: &[&str],
) -> Option<u16> {
    if card_ids.is_empty() || !matches!(pending.kind, SelectionKind::EffectChoice) {
        return None;
    }
    let choices = pending.effect_choices.as_ref()?;
    for &cid in card_ids {
        // Prefer exact source_card match if unique, else match printed card_name in choice label.
        let card_name_lower = game
            .card_data
            .iter()
            .find(|d| card_matches_target(d, cid))
            .map(|d| d.card_name.to_ascii_lowercase());
        if let Some(name_l) = card_name_lower.as_deref().filter(|s| !s.is_empty()) {
            if let Some(matched) = choices.iter().find(|c| {
                c.action_id != PASS
                    && is_legal(mask, c.action_id)
                    && c.label.to_ascii_lowercase().contains(name_l)
            }) {
                return Some(matched.action_id);
            }
        }
        let cid_l = cid.to_ascii_lowercase();
        if let Some(matched) = choices.iter().find(|c| {
            c.action_id != PASS
                && is_legal(mask, c.action_id)
                && c.label.to_ascii_lowercase().contains(&cid_l)
        }) {
            return Some(matched.action_id);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn pick_effect_choice_for_intent(
    game: &Game,
    pending: &digimon_engine::selection::PendingSelection,
    sel_mask: &[f32],
    intent_row: &TraceIntentRow,
    entities: &EntityMap,
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    next_row_idx: usize,
) -> Option<u16> {
    let choices = pending.effect_choices.as_ref()?;
    let affirmative: Vec<_> = choices
        .iter()
        .filter(|c| {
            let lbl = c.label.to_ascii_lowercase();
            c.action_id != PASS
                && is_legal(sel_mask, c.action_id)
                && !lbl.contains("don't")
                && !lbl.contains("decline")
                && !lbl.contains("do not")
        })
        .collect();
    if affirmative.is_empty() {
        return None;
    }
    if affirmative.len() >= 2 {
        // 0. Match explicit Stage 1 `trashed_card_ids` against EffectChoice labels by card name
        //    (e.g. choosing which Option card under a Digimon to trash: "Hurricane Screw Shot").
        let mut candidate_trashed: Vec<&str> = Vec::new();
        if let Some(tids) = intent_row.trashed_card_ids.as_deref() {
            candidate_trashed.extend(tids.iter().map(String::as_str));
        }
        let mut scanned_tr = 0;
        for idx in next_row_idx..trace_rows.len() {
            if consumed_rows.get(idx).copied().unwrap_or(false) {
                continue;
            }
            if scanned_tr >= 2 {
                break;
            }
            scanned_tr += 1;
            if let TraceRow::Intent(nr) = &trace_rows[idx] {
                if nr.seat == pending.selecting_player {
                    if let Some(tids) = nr.trashed_card_ids.as_deref() {
                        candidate_trashed.extend(tids.iter().map(String::as_str));
                    }
                }
            }
        }
        if let Some(action_id) =
            match_effect_choice_by_card_ids(game, pending, sel_mask, &candidate_trashed)
        {
            return Some(action_id);
        }
        // 0b. Honor explicit Stage 1 `trashed_security_seat` hint (e.g. choosing between
        //     "Trash your top security" and "Trash opponent's top security"), checking
        //     the current row, up to 2 immediately preceding same-seat rows (in case a
        //     preceding Optional hint was skipped before a modal followup), and up to 2
        //     unconsumed following same-seat rows.
        let mut effective_sec_seat = intent_row.trashed_security_seat;
        if effective_sec_seat.is_none() && next_row_idx >= 2 {
            let back_start = next_row_idx.saturating_sub(3);
            let back_end = next_row_idx - 1;
            for idx in (back_start..back_end).rev() {
                if let Some(TraceRow::Intent(pr)) = trace_rows.get(idx) {
                    if pr.seat == pending.selecting_player && pr.trashed_security_seat.is_some() {
                        effective_sec_seat = pr.trashed_security_seat;
                        break;
                    }
                }
            }
        }
        if effective_sec_seat.is_none() {
            let mut scanned_sec = 0;
            for idx in next_row_idx..trace_rows.len() {
                if consumed_rows.get(idx).copied().unwrap_or(false) {
                    continue;
                }
                if scanned_sec >= 2 {
                    break;
                }
                scanned_sec += 1;
                if let TraceRow::Intent(nr) = &trace_rows[idx] {
                    if nr.seat == pending.selecting_player && nr.trashed_security_seat.is_some() {
                        effective_sec_seat = nr.trashed_security_seat;
                        break;
                    }
                }
            }
        }
        if let Some(sec_seat) = effective_sec_seat {
            let has_opp_choice = affirmative
                .iter()
                .any(|c| c.label.to_ascii_lowercase().contains("opponent"));
            if has_opp_choice {
                let is_own_sec = sec_seat == pending.selecting_player;
                if let Some(matched) = affirmative.iter().find(|c| {
                    let lbl = c.label.to_ascii_lowercase();
                    if is_own_sec {
                        (lbl.contains("your") || lbl.contains("own")) && !lbl.contains("opponent")
                    } else {
                        lbl.contains("opponent")
                    }
                }) {
                    return Some(matched.action_id);
                }
            }
        }
        // 0c. Disambiguate Battle Area vs Breeding Area prompts (e.g. "Choose a Digimon's
        //     area to digivolve") by checking which area holds `resolved_target_card_id`.
        let battle_area_choice = affirmative
            .iter()
            .find(|c| c.label.to_ascii_lowercase().contains("battle"))
            .map(|c| c.action_id);
        let breeding_area_choice = affirmative
            .iter()
            .find(|c| c.label.to_ascii_lowercase().contains("breeding"))
            .map(|c| c.action_id);
        if let (Some(battle_aid), Some(breeding_aid)) = (battle_area_choice, breeding_area_choice) {
            let mut host_cid = intent_row.resolved_target_card_id.as_deref();
            if host_cid.is_none() {
                let mut scanned_host = 0;
                for idx in next_row_idx..trace_rows.len() {
                    if consumed_rows.get(idx).copied().unwrap_or(false) {
                        continue;
                    }
                    if scanned_host >= 2 {
                        break;
                    }
                    if let TraceRow::Intent(nr) = &trace_rows[idx] {
                        scanned_host += 1;
                        if nr.seat == pending.selecting_player
                            && nr.resolved_target_card_id.is_some()
                        {
                            host_cid = nr.resolved_target_card_id.as_deref();
                            break;
                        }
                    }
                }
            }
            if let Some(hcid) = host_cid {
                let p = game.player(pending.selecting_player);
                let in_battle = p
                    .battle_area
                    .iter()
                    .any(|perm| source_matches_target(perm.top_card(), &game.card_data, hcid));
                let in_breeding = p
                    .breeding_area
                    .as_ref()
                    .is_some_and(|perm| {
                        source_matches_target(perm.top_card(), &game.card_data, hcid)
                    });
                if in_breeding && !in_battle {
                    return Some(breeding_aid);
                }
                if in_battle && !in_breeding {
                    return Some(battle_aid);
                }
            }
        }
        // 1. Disambiguate modal cost branches by Stage 1 decisionId family FIRST
        //    (e.g. `place-hand-*` -> "Place ... under ...", `discard-*` -> "Trash ..."),
        //    scanning ahead up to 2 unconsumed same-seat rows if an Optional hint precedes it.
        let mut candidate_decisions: Vec<(&str, Option<&str>)> = Vec::new();
        let intent_is_concrete_decision = matches!(
            &intent_row.intent,
            AegisIntent::RespondDecision {
                response: AegisDecisionResponse::SelectCards { .. }
                    | AegisDecisionResponse::ChooseTargets { .. },
                ..
            }
        );
        if let AegisIntent::RespondDecision { decision_id, .. } = &intent_row.intent {
            candidate_decisions.push((decision_id.as_str(), intent_row.from_zone.as_deref()));
        }
        if !intent_is_concrete_decision {
            let mut scanned_did = 0;
            for idx in next_row_idx..trace_rows.len() {
                if consumed_rows.get(idx).copied().unwrap_or(false) {
                    continue;
                }
                if scanned_did >= 2 {
                    break;
                }
                if let TraceRow::Intent(nr) = &trace_rows[idx] {
                    scanned_did += 1;
                    if nr.seat == pending.selecting_player {
                        if let AegisIntent::RespondDecision {
                            decision_id,
                            response,
                        } = &nr.intent
                        {
                            candidate_decisions.push((decision_id.as_str(), nr.from_zone.as_deref()));
                            if matches!(
                                response,
                                AegisDecisionResponse::SelectCards { .. }
                                    | AegisDecisionResponse::ChooseTargets { .. }
                            ) {
                                break;
                            }
                        }
                    }
                }
            }
        }
        for (decision_id, fz) in candidate_decisions {
            if decision_id.starts_with("place-sec-") {
                let want_sources = fz.is_some_and(|z| {
                    let zl = z.to_ascii_lowercase();
                    zl.contains("digivolution") || zl.contains("source")
                });
                if let Some(matched) = affirmative.iter().find(|c| {
                    let lbl = c.label.to_ascii_lowercase();
                    if want_sources {
                        lbl.contains("source") || lbl.contains("digivolution")
                    } else {
                        lbl.contains("hand")
                    }
                }) {
                    return Some(matched.action_id);
                }
            } else if decision_id.starts_with("ret-src-") {
                if let Some(matched) = affirmative.iter().find(|c| {
                    let lbl = c.label.to_ascii_lowercase();
                    lbl.contains("source") || lbl.contains("digivolution")
                }) {
                    return Some(matched.action_id);
                }
            } else if decision_id.starts_with("place-hand-")
                || decision_id.starts_with("place-trash-")
                || decision_id.starts_with("place-tgt-")
                || decision_id.starts_with("rev-place-")
            {
                if let Some(matched) = affirmative.iter().find(|c| {
                    let lbl = c.label.to_ascii_lowercase();
                    lbl.contains("under") || lbl.contains("place") || lbl.contains("digivolution")
                }) {
                    return Some(matched.action_id);
                }
            } else if decision_id.starts_with("rev-pick-") {
                if let Some(matched) = affirmative.iter().find(|c| {
                    let lbl = c.label.to_ascii_lowercase();
                    lbl.contains("add") && lbl.contains("hand")
                }) {
                    return Some(matched.action_id);
                }
            } else if decision_id.starts_with("trash-src-") {
                if let Some(matched) = affirmative.iter().find(|c| {
                    let lbl = c.label.to_ascii_lowercase();
                    (lbl.contains("trash") || lbl.contains("source") || lbl.contains("digivolution"))
                        && (lbl.contains("under")
                            || lbl.contains("tamer")
                            || lbl.contains("source")
                            || lbl.contains("digivolution"))
                }) {
                    return Some(matched.action_id);
                }
            } else if decision_id.starts_with("discard-") {
                if let Some(matched) = affirmative.iter().find(|c| {
                    let lbl = c.label.to_ascii_lowercase();
                    lbl.contains("trash") || lbl.contains("discard")
                }) {
                    return Some(matched.action_id);
                }
            } else if decision_id.starts_with("trash-src-") {
                if let Some(matched) = affirmative.iter().find(|c| {
                    let lbl = c.label.to_ascii_lowercase();
                    lbl.contains("face-down")
                        || lbl.contains("source")
                        || lbl.contains("under")
                        || lbl.contains("trash")
                }) {
                    return Some(matched.action_id);
                }
            }
        }
        // 2. Honor explicit Stage 1 origin zone hint (e.g. `from_zone: "digivolutionCards"`),
        //    scanning ahead up to 2 unconsumed same-seat rows if a tuck/pre-step precedes `eff-play`.
        let mut effective_from_zone = intent_row.from_zone.as_deref();
        if effective_from_zone.is_none() {
            let mut scanned = 0;
            for idx in next_row_idx..trace_rows.len() {
                if consumed_rows.get(idx).copied().unwrap_or(false) {
                    continue;
                }
                if scanned >= 2 {
                    break;
                }
                scanned += 1;
                if let TraceRow::Intent(nr) = &trace_rows[idx] {
                    if nr.seat == pending.selecting_player && nr.from_zone.is_some() {
                        effective_from_zone = nr.from_zone.as_deref();
                        break;
                    }
                }
            }
        }
        if let Some(fz) = effective_from_zone {
            let fz_l = fz.to_ascii_lowercase();
            let wants_sources = fz_l.contains("digivolution") || fz_l.contains("source");
            let wants_hand = fz_l.contains("hand");
            let wants_trash = fz_l.contains("trash");
            let wants_security = fz_l.contains("security");
            if let Some(matched) = affirmative.iter().find(|c| {
                let lbl = c.label.to_ascii_lowercase();
                (wants_sources && (lbl.contains("source") || lbl.contains("digivolution")))
                    || (wants_hand && lbl.contains("hand"))
                    || (wants_trash && lbl.contains("trash"))
                    || (wants_security && lbl.contains("security"))
            }) {
                return Some(matched.action_id);
            }
        }
        // 3. Otherwise inspect which labeled zone actually holds the target card on live board.
        let target_cid = match &intent_row.intent {
            AegisIntent::RespondDecision {
                response:
                    AegisDecisionResponse::SelectCards { instance_ids }
                    | AegisDecisionResponse::ChooseTargets { instance_ids },
                ..
            } => instance_ids
                .first()
                .and_then(|id| entities.card_id_for(id))
                .or(intent_row.resolved_card_id.as_deref()),
            _ => intent_row.resolved_card_id.as_deref(),
        };
        if let Some(cid) = target_cid {
            if let Some(matched) = affirmative.iter().find(|c| {
                let lbl = c.label.to_ascii_lowercase();
                card_exists_in_labeled_zone(
                    game,
                    pending.selecting_player,
                    pending.source_permanent,
                    &lbl,
                    cid,
                ) == Some(true)
            }) {
                return Some(matched.action_id);
            }
        }
    }
    Some(affirmative[0].action_id)
}

fn resolve_intent_action(
    game: &Game,
    mask: &[f32],
    actor: u8,
    row: &TraceIntentRow,
    entities: &EntityMap,
    plan_queue: &mut VecDeque<PendingPlanStep>,
) -> Result<u16, String> {
    match &row.intent {
        AegisIntent::Mulligan { keep } => {
            let id = if *keep { 0 } else { 1 };
            if is_legal(mask, id) {
                Ok(id)
            } else {
                Err(format!("mulligan action {id} not legal in phase {:?}", game.current_phase))
            }
        }
        AegisIntent::HatchEgg => {
            if is_legal(mask, HATCH) {
                Ok(HATCH)
            } else {
                Err("hatchEgg not legal".to_string())
            }
        }
        AegisIntent::MoveFromBreeding { .. } => {
            if is_legal(mask, MOVE_FROM_BREEDING) {
                Ok(MOVE_FROM_BREEDING)
            } else {
                Err("moveFromBreeding not legal".to_string())
            }
        }
        AegisIntent::EndPhase { .. } => {
            if game.turn_player() != actor {
                return Err(format!(
                    "endPhase for seat {actor} not legal when turn_player is {}",
                    game.turn_player()
                ));
            }
            if is_legal(mask, PASS) {
                Ok(PASS)
            } else {
                Err(format!("pass/decline not legal in phase {:?}", game.current_phase))
            }
        }
        AegisIntent::DeclineBlock => {
            if is_legal(mask, PASS) {
                Ok(PASS)
            } else {
                Err(format!("pass/decline not legal in phase {:?}", game.current_phase))
            }
        }
        AegisIntent::Surrender => Ok(CONCEDE_GAME),

        AegisIntent::PlayCard {
            instance_id,
            digi_xros,
            assembly,
            ..
        } => {
            let card_id = entities
                .card_id_for(instance_id)
                .ok_or_else(|| format!("unresolved playCard instanceId {instance_id}"))?;
            let hand_idx = find_hand_index(game, actor, card_id)
                .ok_or_else(|| format!("playCard {card_id} not in seat {actor} hand"))?;
            let action_id = PLAY_HAND_START + hand_idx;
            if !is_legal(mask, action_id) {
                return Err(format!("playCard {card_id} (action {action_id}) not legal"));
            }
            if let Some(plan) = digi_xros.as_ref() {
                for mat_id in &plan.material_instance_ids {
                    if let Some(cid) = entities.card_id_for(mat_id) {
                        plan_queue.push_back(PendingPlanStep::TargetCardId(cid.to_string()));
                    }
                }
                plan_queue.push_back(PendingPlanStep::DeclineIfOptional);
            } else if let Some(plan) = assembly.as_ref() {
                let mats: Vec<String> = plan
                    .material_instance_ids
                    .iter()
                    .filter_map(|mat_id| entities.card_id_for(mat_id).map(str::to_string))
                    .collect();
                if !mats.is_empty() {
                    plan_queue.push_back(PendingPlanStep::MaterialSet(mats));
                }
                plan_queue.push_back(PendingPlanStep::DeclineIfOptional);
            }
            Ok(action_id)
        }

        AegisIntent::Digivolve {
            permanent_id,
            instance_id,
            ..
        } => {
            let card_id = entities
                .card_id_for(instance_id)
                .ok_or_else(|| format!("unresolved digivolve hand instanceId {instance_id}"))?;
            let hand_idx = find_hand_index(game, actor, card_id)
                .ok_or_else(|| format!("digivolve card {card_id} not in seat {actor} hand"))?;
            let target_slot = if entities.is_breeding_permanent(game, actor, permanent_id)
                && is_legal(mask, encode_digivolve(hand_idx, 14))
            {
                Some(14u16)
            } else {
                entities
                    .card_id_for(permanent_id)
                    .and_then(|tcid| {
                        // Prefer bound permanent slot when legal, then unbound matching slot, then any legal slot with matching top card.
                        find_field_slot_for_perm(game, entities, actor, permanent_id, tcid)
                            .filter(|&slot| is_legal(mask, encode_digivolve(hand_idx, slot)))
                            .or_else(|| {
                                game.player(actor)
                                    .battle_area
                                    .iter()
                                    .enumerate()
                                    .find_map(|(i, p)| {
                                        let slot = i as u16;
                                        (p.top_card().card_id(&game.card_data) == tcid
                                            && is_legal(mask, encode_digivolve(hand_idx, slot)))
                                        .then_some(slot)
                                    })
                            })
                    })
                    .or_else(|| {
                        // Fallback: check breeding area or single legal digivolve slot for this hand card
                        (0..=14u16).find(|&slot| is_legal(mask, encode_digivolve(hand_idx, slot)))
                    })
            }
            .ok_or_else(|| format!("no legal digivolve slot for {card_id} onto {permanent_id}"))?;
            let action_id = encode_digivolve(hand_idx, target_slot);
            if is_legal(mask, action_id) {
                Ok(action_id)
            } else {
                Err(format!("digivolve {card_id} -> slot {target_slot} not legal"))
            }
        }

        AegisIntent::DnaDigivolve {
            material_permanent_ids,
            instance_id,
        } => {
            let card_id = entities
                .card_id_for(instance_id)
                .ok_or_else(|| format!("unresolved dnaDigivolve instanceId {instance_id}"))?;
            let hand_idx = find_hand_index(game, actor, card_id)
                .ok_or_else(|| format!("dnaDigivolve card {card_id} not in hand"))?;
            let action_id = DNA_DIGIVOLVE_START + hand_idx;
            if !is_legal(mask, action_id) {
                return Err(format!("dnaDigivolve {card_id} (action {action_id}) not legal"));
            }
            let mats: Vec<String> = material_permanent_ids
                .iter()
                .filter_map(|mat_perm| entities.card_id_for(mat_perm).map(str::to_string))
                .collect();
            if !mats.is_empty() {
                plan_queue.push_back(PendingPlanStep::MaterialSet(mats));
            }
            Ok(action_id)
        }

        AegisIntent::Attack {
            attacker_permanent_id,
            target,
            ..
        } => {
            let atk_card = entities
                .card_id_for(attacker_permanent_id)
                .ok_or_else(|| format!("unresolved attacker {attacker_permanent_id}"))?;
            let opp = 1 - actor;
            let tgt_slot = match target {
                AegisAttackTarget::Player => SECURITY_TARGET,
                AegisAttackTarget::Permanent { permanent_id } => {
                    let def_card = entities
                        .card_id_for(permanent_id)
                        .ok_or_else(|| format!("unresolved attack defender {permanent_id}"))?;
                    find_field_slot_for_perm(game, entities, opp, permanent_id, def_card)
                        .ok_or_else(|| format!("defender {def_card} not on opponent field"))?
                }
            };
            // Two-step effect-initiated attack ("1 of your Digimon may attack"):
            // step 1 selects attacker in OwnField (100 + slot), step 2 declares target.
            if let Some(pending) = &game.pending_selection {
                if matches!(pending.kind, SelectionKind::OwnField)
                    && pending.selecting_player == actor
                    && pending.prompt.to_ascii_lowercase().contains("attack")
                {
                    let own_slot = find_field_slot_for_perm(
                        game,
                        entities,
                        actor,
                        attacker_permanent_id,
                        atk_card,
                    )
                    .filter(|&slot| is_legal(mask, 100 + slot))
                    .or_else(|| {
                        game.player(actor)
                            .battle_area
                            .iter()
                            .enumerate()
                            .find_map(|(i, p)| {
                                let slot = i as u16;
                                (source_matches_target(p.top_card(), &game.card_data, atk_card)
                                    && is_legal(mask, 100 + slot))
                                .then_some(slot)
                            })
                    });
                    if let Some(slot) = own_slot {
                        plan_queue.push_front(PendingPlanStep::AttackAction(encode_attack(
                            slot, tgt_slot,
                        )));
                        return Ok(100 + slot);
                    }
                }
            }
            let atk_slot = find_field_slot_for_perm(
                game,
                entities,
                actor,
                attacker_permanent_id,
                atk_card,
            )
            .filter(|&slot| is_legal(mask, encode_attack(slot, tgt_slot)))
            .or_else(|| {
                game.player(actor)
                    .battle_area
                    .iter()
                    .enumerate()
                    .find_map(|(i, p)| {
                        let slot = i as u16;
                        (source_matches_target(p.top_card(), &game.card_data, atk_card)
                            && is_legal(mask, encode_attack(slot, tgt_slot)))
                        .then_some(slot)
                    })
            })
            .or_else(|| {
                find_field_slot_for_perm(game, entities, actor, attacker_permanent_id, atk_card)
            })
            .ok_or_else(|| format!("attacker {atk_card} not on seat {actor} field"))?;
            let action_id = encode_attack(atk_slot, tgt_slot);
            if is_legal(mask, action_id) {
                Ok(action_id)
            } else {
                Err(format!("attack slot {atk_slot} -> {tgt_slot} not legal"))
            }
        }

        AegisIntent::DeclareBlock { blocker_permanent_id } => {
            let cid = entities
                .card_id_for(blocker_permanent_id)
                .ok_or_else(|| format!("unresolved blocker {blocker_permanent_id}"))?;
            let slot = find_field_slot_for_perm(game, entities, actor, blocker_permanent_id, cid)
                .ok_or_else(|| format!("blocker {cid} not on seat {actor} field"))?;
            let action_id = encode_attack(0, slot);
            if is_legal(mask, action_id) {
                Ok(action_id)
            } else {
                Err(format!("declareBlock slot {slot} not legal"))
            }
        }

        AegisIntent::RespondEvade { accept, .. } => resolve_keyword_optional_prompt(
            game,
            mask,
            *accept,
            digimon_engine::enums::Keyword::Evade,
            "evade",
            plan_queue,
        ),

        AegisIntent::RespondBarrier { accept, .. } => resolve_keyword_optional_prompt(
            game,
            mask,
            *accept,
            digimon_engine::enums::Keyword::Barrier,
            "barrier",
            plan_queue,
        ),

        AegisIntent::RespondCounter {
            source_instance_id,
            ..
        } => {
            if let Some(id_hint) = source_instance_id.as_deref() {
                let cid = entities.card_id_for(id_hint).unwrap_or(id_hint);
                match_selection_card(game, mask, cid)
            } else {
                resolve_optional_prompt(game, mask, false, None)
            }
        }

        AegisIntent::RespondAlliance { ally_permanent_id } => {
            if let Some(pid) = ally_permanent_id.as_deref() {
                let cid = entities.card_id_for(pid).unwrap_or(pid);
                match_selection_card(game, mask, cid)
            } else {
                resolve_optional_prompt(game, mask, false, None)
            }
        }

        AegisIntent::ActivateEffect {
            source_instance_id, ..
        } => {
            let cid = row
                .resolved_card_id
                .as_deref()
                .or_else(|| entities.card_id_for(source_instance_id))
                .unwrap_or(source_instance_id);
            resolve_effect_activation(game, mask, actor, cid)
        }

        AegisIntent::RespondDecision {
            decision_id,
            response,
        } => {
            if let Some(pending) = &game.pending_selection {
                // `arts-evo-*` exclusively answers `<Arts Digivolve>` `OwnField` prompts and
                // must never be consumed early by an unrelated field target prompt (e.g.
                // `BT25-057`'s "gain <Rush> and attack" OwnField).
                if decision_id.starts_with("arts-evo-")
                    && !(matches!(pending.kind, SelectionKind::OwnField)
                        && pending
                            .prompt
                            .to_ascii_lowercase()
                            .contains("arts digivolve"))
                {
                    return Err(format!(
                        "arts-evo decision requires Arts Digivolve OwnField, got {:?} (prompt={})",
                        pending.kind, pending.prompt
                    ));
                }
                // `/ir-3-*` denotes an `[End of Your Turn]` trigger in Aegis and must not
                // accept a Main-phase `OuterOptional` Replacement (e.g. `EX13-060`'s
                // `[Your Turn][OPT] on_ally_played` firing right after its own Assembly play).
                if decision_id.contains("/ir-3-")
                    && matches!(pending.kind, SelectionKind::Replacement)
                    && pending.previous_phase == GamePhase::Main
                {
                    return Err(format!(
                        "end-of-turn decision {decision_id} cannot accept Main-phase Replacement (prompt={})",
                        pending.prompt
                    ));
                }
                // `ChooseTargets` targets permanents on the field and must never hijack a
                // hand discard/selection prompt (`SelectionKind::Hand`); similarly, a
                // `SelectCards` tagged `from_zone: "trash"` must not match a hand card.
                if matches!(pending.kind, SelectionKind::Hand) {
                    if matches!(response, AegisDecisionResponse::ChooseTargets { .. }) {
                        return Err(format!(
                            "chooseTargets cannot answer Hand selection (prompt={})",
                            pending.prompt
                        ));
                    }
                    if matches!(response, AegisDecisionResponse::SelectCards { .. })
                        && row.from_zone.as_deref() == Some("trash")
                    {
                        return Err(format!(
                            "selectCards(from_zone=trash) cannot answer Hand selection (prompt={})",
                            pending.prompt
                        ));
                    }
                }
                // `eff-play-*` plays/uses a card and must never hijack a non-DNA `"Digivolve into ..."`
                // Hand selection (which belongs to `eff-evo-*`).
                if decision_id.starts_with("eff-play-")
                    && matches!(pending.kind, SelectionKind::Hand)
                    && {
                        let pl = pending.prompt.to_ascii_lowercase();
                        pl.contains("digivolv") && !pl.contains("dna")
                    }
                {
                    return Err(format!(
                        "eff-play decision {decision_id} cannot answer digivolve Hand selection ({})",
                        pending.prompt
                    ));
                }
                // `SelectCards` for playing a card from hand/trash (`eff-play-*`, or non-`eff-evo`
                // `SelectCards` with `from_zone: "hand"|"trash"`) must never hijack a field-target
                // selection (`OwnField | OppField | AnyField`), except DNA partner prompts.
                if matches!(
                    pending.kind,
                    SelectionKind::OwnField | SelectionKind::OppField | SelectionKind::AnyField
                ) && !pending.prompt.to_ascii_lowercase().contains("dna")
                    && matches!(response, AegisDecisionResponse::SelectCards { .. })
                    && (decision_id.starts_with("eff-play-")
                        || (!decision_id.starts_with("eff-evo-")
                            && matches!(row.from_zone.as_deref(), Some("hand" | "trash"))))
                {
                    return Err(format!(
                        "selectCards({decision_id}) from {:?} cannot answer field selection {:?} (prompt={})",
                        row.from_zone, pending.kind, pending.prompt
                    ));
                }
                // `trash-src-*` trashes a digivolution card and must not answer attack-redirect prompts.
                if decision_id.starts_with("trash-src-")
                    && pending
                        .prompt
                        .to_ascii_lowercase()
                        .contains("attack target")
                {
                    return Err(format!(
                        "trash-src decision {decision_id} cannot answer attack-redirect prompt ({})",
                        pending.prompt
                    ));
                }
                if matches!(response, AegisDecisionResponse::Optional { accept: true })
                    && pending.is_optional
                    && is_legal(mask, PASS)
                    && pending
                        .prompt
                        .to_ascii_lowercase()
                        .contains("attack target")
                    && row.resolved_card_id.as_deref().is_some_and(|cid| {
                        !pending_source_card_matches(game, pending, cid)
                    })
                {
                    return Err(format!(
                        "optional accept for {:?} cannot hijack optional attack-redirect prompt ({})",
                        row.resolved_card_id, pending.prompt
                    ));
                }
                // `rev-pick-*` / `rev-place-*` select a revealed card from `SelectReveal` /
                // `RevealBucket` and must never be consumed directly by a preceding modal
                // `EffectChoice` (e.g. `BT24-058` revealing a copy of itself while asking
                // "Add to hand or place as bottom digivolution card?"): fail here so
                // `pre-RespondDecision` resolves the modal `EffectChoice` first.
                if matches!(pending.kind, SelectionKind::EffectChoice)
                    && (decision_id.starts_with("rev-pick-")
                        || decision_id.starts_with("rev-place-")
                        || decision_id.starts_with("place-sec-")
                        || decision_id.starts_with("ret-src-"))
                {
                    return Err(format!(
                        "card-pick decision {decision_id} cannot directly answer EffectChoice ({})",
                        pending.prompt
                    ));
                }
                // On 2-bucket reveal prompts ("Add ... to hand and place ... under ..."),
                // `rev-place-*` belongs to bucket >= 1 and must not hijack bucket 0 ("to hand").
                if let SelectionKind::RevealBucket { bucket_index, .. } = pending.kind {
                    let pl = pending.prompt.to_ascii_lowercase();
                    let is_hand_then_place = pl.contains("to hand") && pl.contains("place");
                    if is_hand_then_place && decision_id.starts_with("rev-place-") && bucket_index == 0
                    {
                        return Err(format!(
                            "rev-place decision {decision_id} cannot answer hand bucket 0 ({})",
                            pending.prompt
                        ));
                    }
                    if is_hand_then_place && decision_id.starts_with("rev-pick-") && bucket_index >= 1
                    {
                        return Err(format!(
                            "rev-pick decision {decision_id} cannot answer place bucket {bucket_index} ({})",
                            pending.prompt
                        ));
                    }
                }
                if let (
                    AegisDecisionResponse::Optional { accept: true },
                    Some(sec_seat),
                    SelectionKind::EffectChoice,
                ) = (response, row.trashed_security_seat, &pending.kind)
                {
                    if let Some(choices) = &pending.effect_choices {
                        let is_own_sec = sec_seat == pending.selecting_player;
                        if let Some(matched) = choices.iter().find(|c| {
                            let lbl = c.label.to_ascii_lowercase();
                            c.action_id != PASS
                                && is_legal(mask, c.action_id)
                                && !lbl.contains("don't")
                                && !lbl.contains("decline")
                                && !lbl.contains("do not")
                                && if is_own_sec {
                                    (lbl.contains("your") || lbl.contains("own"))
                                        && !lbl.contains("opponent")
                                } else {
                                    lbl.contains("opponent")
                                }
                        }) {
                            return Ok(matched.action_id);
                        }
                    }
                }
                let p_low = pending.prompt.to_ascii_lowercase();
                let is_trash_return_continuation = matches!(
                    pending.kind,
                    SelectionKind::CountCappedMultiSelect { min, max, picked, .. }
                        if min == max && picked > 0
                ) && p_low.is_empty()
                    && !pending.valid_action_ids.is_empty()
                    && pending
                        .valid_action_ids
                        .iter()
                        .all(|&a| (TRASH_EFFECT_START..TRASH_EFFECT_END).contains(&a));
                let is_deck_return_prompt = is_trash_return_continuation
                    || (p_low.contains("return")
                        && (p_low.contains("deck")
                            || p_low.contains("bottom")
                            || p_low.contains("top")));
                if (decision_id.starts_with("eff-play-") || decision_id.starts_with("xros-mat-"))
                    && is_deck_return_prompt
                    && !p_low.contains("play")
                    && !p_low.contains("use")
                {
                    return Err(format!(
                        "play/xros decision {decision_id} cannot answer deck-return prompt ({})",
                        pending.prompt
                    ));
                }
                if decision_id.starts_with("eff-evo-")
                    && is_deck_return_prompt
                    && !p_low.contains("digivolv")
                {
                    return Err(format!(
                        "eff-evo decision {decision_id} cannot answer deck-return prompt ({})",
                        pending.prompt
                    ));
                }
            }
            let effective_card_hint = if decision_id.starts_with("replacement/")
                && matches!(response, AegisDecisionResponse::Optional { accept: true })
                && game.pending_selection.as_ref().is_some_and(|p| {
                    matches!(p.kind, SelectionKind::Replacement)
                        && p.prompt.starts_with("May accept replacement:")
                })
            {
                None
            } else if decision_id.contains("/keyword/")
                && matches!(response, AegisDecisionResponse::Optional { accept: true })
            {
                if let (Some(cid), Some(p)) = (
                    row.resolved_card_id.as_deref(),
                    game.pending_selection.as_ref(),
                ) {
                    if matches!(
                        p.kind,
                        SelectionKind::Replacement
                            | SelectionKind::EffectChoice
                            | SelectionKind::TriggerOrder
                    ) && !pending_source_card_matches(game, p, cid)
                        && handle_host_top_card_matches(game, p.source_card, cid)
                    {
                        game.card_data_for_handle(p.source_card)
                            .map(|d| d.card_id.as_str())
                    } else if matches!(p.kind, SelectionKind::TriggerOrder) {
                        p.effect_choices
                            .as_ref()
                            .and_then(|cs| {
                                cs.iter().find_map(|c| {
                                    (c.action_id != PASS && is_legal(mask, c.action_id))
                                        .then_some(c.source_card)
                                        .flatten()
                                        .filter(|&h| handle_host_top_card_matches(game, h, cid))
                                        .and_then(|h| game.card_data_for_handle(h))
                                        .map(|d| d.card_id.as_str())
                                })
                            })
                            .or(Some(cid))
                    } else {
                        Some(cid)
                    }
                } else {
                    row.resolved_card_id.as_deref()
                }
            } else {
                row.resolved_card_id.as_deref()
            };
            let res = resolve_decision_response_with_zone(
                game,
                mask,
                response,
                effective_card_hint,
                row.resolved_target_card_id.as_deref(),
                row.trashed_card_ids.as_deref(),
                row.from_zone.as_deref(),
                entities,
                plan_queue,
            );
            if res.is_ok() {
                if let Some(n) = row.de_digivolve_count {
                    // Preserve FIFO order across multi-target `<De-Digivolve N>` selections
                    // (e.g. `LM-067` selecting target 1 with count 3 then target 2 with count 1)
                    // while staying ahead of `DeclineIfOptional` and any paused `TriggerKey`s.
                    let mut counts: Vec<PendingPlanStep> = Vec::new();
                    plan_queue.retain(|s| {
                        if matches!(s, PendingPlanStep::DeDigivolveCount(_)) {
                            counts.push(s.clone());
                            false
                        } else {
                            true
                        }
                    });
                    counts.push(PendingPlanStep::DeDigivolveCount(n));
                    push_plan_front(plan_queue, counts);
                }
            }
            res
        }

        other => Err(format!("unmapped Aegis intent {other:?}")),
    }
}

fn resolve_effect_activation(
    game: &Game,
    mask: &[f32],
    actor: u8,
    card_id: &str,
) -> Result<u16, String> {
    let ranges = [
        FIELD_EFFECT_START..FIELD_EFFECT_END,
        HAND_EFFECT_START..HAND_EFFECT_END,
        TRASH_EFFECT_START..TRASH_EFFECT_END,
    ];
    for range in ranges {
        for action_id in range {
            if !is_legal(mask, action_id) {
                continue;
            }
            let exp = digimon_engine::action::explain::explain_action(game, actor, action_id);
            if exp.card_id.as_deref() == Some(card_id) {
                return Ok(action_id);
            }
        }
    }
    Err(format!("activateEffect {card_id} not legal in phase {:?}", game.current_phase))
}

fn resolve_keyword_optional_prompt(
    game: &Game,
    mask: &[f32],
    accept: bool,
    keyword: digimon_engine::enums::Keyword,
    keyword_needle: &str,
    plan_queue: &mut VecDeque<PendingPlanStep>,
) -> Result<u16, String> {
    if !accept {
        return resolve_optional_prompt(game, mask, false, None);
    }
    if let Some(pending) = &game.pending_selection {
        if matches!(
            pending.kind,
            SelectionKind::TriggerOrder | SelectionKind::EffectChoice
        ) {
            let bracketed_ascii = format!("<{keyword_needle}>");
            let bracketed_fullwidth = format!("＜{keyword_needle}＞");
            if let Some(choices) = &pending.effect_choices {
                let matched = choices.iter().find(|c| {
                    c.action_id != PASS
                        && is_legal(mask, c.action_id)
                        && (c.keyword == Some(keyword)
                            || c.label.to_ascii_lowercase().contains(keyword_needle)
                            || c.source_card
                                .and_then(|h| game.card_data_for_handle(h))
                                .is_some_and(|cd| {
                                    let eff = cd.effect_text.to_ascii_lowercase();
                                    let inh = cd.inherited_text.to_ascii_lowercase();
                                    cd.keywords.contains(&keyword)
                                        || eff.contains(&bracketed_ascii)
                                        || eff.contains(&bracketed_fullwidth)
                                        || inh.contains(&bracketed_ascii)
                                        || inh.contains(&bracketed_fullwidth)
                                }))
                });
                if let Some(entry) = matched {
                    // Selecting `<Barrier>`/`<Evade>` from TriggerOrder or a multi-replacement
                    // EffectChoice immediately opens its follow-up Replacement `[59]` accept gate;
                    // queue AcceptReplacement at the front so it runs before any paused outer triggers.
                    plan_queue.push_front(PendingPlanStep::AcceptReplacement);
                    return Ok(entry.action_id);
                }
            }
            let action = resolve_optional_prompt(game, mask, true, None)?;
            plan_queue.push_front(PendingPlanStep::AcceptReplacement);
            return Ok(action);
        }
    }
    resolve_optional_prompt(game, mask, true, None)
}

fn upcoming_row_answers_combat_timing(
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    sel_actor: u8,
    phase: GamePhase,
    max_scan: usize,
) -> bool {
    let mut scanned = 0;
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        let TraceRow::Intent(row) = &trace_rows[idx] else {
            continue;
        };
        if scanned >= max_scan {
            break;
        }
        scanned += 1;
        if matches!(
            row.intent,
            AegisIntent::EndPhase { .. }
                | AegisIntent::HatchEgg
                | AegisIntent::MoveFromBreeding { .. }
                | AegisIntent::PlayCard { .. }
                | AegisIntent::Digivolve { .. }
                | AegisIntent::DnaDigivolve { .. }
                | AegisIntent::Attack { .. }
                | AegisIntent::Surrender
        ) {
            break;
        }
        if row.seat != sel_actor {
            continue;
        }
        let matches_phase = match phase {
            GamePhase::BlockTiming => matches!(row.intent, AegisIntent::DeclareBlock { .. }),
            GamePhase::AllianceTiming => matches!(row.intent, AegisIntent::RespondAlliance { .. }),
            GamePhase::CounterTiming => matches!(row.intent, AegisIntent::RespondCounter { .. }),
            _ => false,
        };
        if matches_phase {
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn pick_unrecorded_trash_return_action(
    game: &Game,
    pending: &digimon_engine::selection::PendingSelection,
    sel_mask: &[f32],
    sel_actor: u8,
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    entities: &EntityMap,
) -> Option<u16> {
    if !matches!(
        pending.kind,
        SelectionKind::Trash | SelectionKind::CountCappedMultiSelect { .. }
    ) {
        return None;
    }
    let p_low = pending.prompt.to_ascii_lowercase();
    let is_trash_return_continuation = matches!(
        pending.kind,
        SelectionKind::CountCappedMultiSelect { min, max, picked, .. }
            if min == max && picked > 0
    ) && p_low.is_empty()
        && !pending.valid_action_ids.is_empty()
        && pending
            .valid_action_ids
            .iter()
            .all(|&a| (TRASH_EFFECT_START..TRASH_EFFECT_END).contains(&a));
    if !is_trash_return_continuation
        && (!p_low.contains("return")
            || !p_low.contains("trash")
            || !(p_low.contains("deck") || p_low.contains("bottom") || p_low.contains("top")))
    {
        return None;
    }
    let mut needed: HashMap<String, usize> = HashMap::new();
    let mut has_upcoming_play_or_xros = false;
    let mut scanned = 0usize;
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        let TraceRow::Intent(row) = &trace_rows[idx] else {
            continue;
        };
        if matches!(
            row.intent,
            AegisIntent::EndPhase { .. }
                | AegisIntent::HatchEgg
                | AegisIntent::MoveFromBreeding { .. }
                | AegisIntent::PlayCard { .. }
                | AegisIntent::Digivolve { .. }
                | AegisIntent::DnaDigivolve { .. }
                | AegisIntent::Attack { .. }
                | AegisIntent::Surrender
        ) {
            break;
        }
        if scanned >= 12 {
            break;
        }
        scanned += 1;
        if row.seat != sel_actor {
            continue;
        }
        if let AegisIntent::RespondDecision {
            decision_id,
            response:
                AegisDecisionResponse::SelectCards { instance_ids }
                | AegisDecisionResponse::ChooseTargets { instance_ids },
        } = &row.intent
        {
            if decision_id.starts_with("eff-play-") || decision_id.starts_with("xros-mat-") {
                has_upcoming_play_or_xros = true;
                for id in instance_ids {
                    if let Some(cid) = row
                        .resolved_ids
                        .get(id)
                        .map(String::as_str)
                        .or(row.resolved_card_id.as_deref())
                        .or_else(|| entities.card_id_for(id))
                    {
                        *needed.entry(cid.to_string()).or_insert(0) += 1;
                    }
                }
            }
        }
    }
    if pending.is_optional && !has_upcoming_play_or_xros {
        return None;
    }
    let trash = &game.player(pending.zone_owner.unwrap_or(sel_actor)).trash;
    // Count only still-unpicked legal trash slots (CountCappedMultiSelect keeps
    // previously accumulated picks in `trash` until the final pick commits).
    let mut legal_trash_counts: HashMap<String, usize> = HashMap::new();
    for &aid in &pending.valid_action_ids {
        if aid == PASS
            || !is_legal(sel_mask, aid)
            || !(TRASH_EFFECT_START..TRASH_EFFECT_END).contains(&aid)
        {
            continue;
        }
        let idx = (aid - TRASH_EFFECT_START) as usize;
        if let Some(cd) = trash.get(idx).and_then(|c| game.card_data.get(c.data_index)) {
            *legal_trash_counts.entry(cd.card_id.clone()).or_insert(0) += 1;
        }
    }
    let mut excess_pick: Option<u16> = None;
    let mut fallback: Option<u16> = None;
    for &aid in &pending.valid_action_ids {
        if aid == PASS
            || !is_legal(sel_mask, aid)
            || !(TRASH_EFFECT_START..TRASH_EFFECT_END).contains(&aid)
        {
            continue;
        }
        if fallback.is_none() {
            fallback = Some(aid);
        }
        let idx = (aid - TRASH_EFFECT_START) as usize;
        if let Some(cid) = trash
            .get(idx)
            .and_then(|c| game.card_data.get(c.data_index))
            .map(|cd| cd.card_id.as_str())
        {
            let avail = legal_trash_counts.get(cid).copied().unwrap_or(0);
            let req = needed.get(cid).copied().unwrap_or(0);
            if req == 0 {
                return Some(aid);
            }
            if excess_pick.is_none() && avail > req {
                excess_pick = Some(aid);
            }
        }
    }
    excess_pick.or(fallback)
}

fn next_immediate_row_has_unsuspended_target(
    game: &Game,
    pending: &digimon_engine::selection::PendingSelection,
    sel_mask: &[f32],
    trace_rows: &[TraceRow],
    consumed_rows: &[bool],
    start_idx: usize,
    entities: &EntityMap,
) -> bool {
    for idx in start_idx..trace_rows.len() {
        if consumed_rows.get(idx).copied().unwrap_or(false) {
            continue;
        }
        match &trace_rows[idx] {
            TraceRow::Intent(TraceIntentRow {
                intent: AegisIntent::Ready | AegisIntent::Other,
                ..
            })
            | TraceRow::Reveal(_) => continue,
            TraceRow::Intent(ir) => {
                if ir.seat != pending.selecting_player {
                    return false;
                }
                if let AegisIntent::RespondDecision {
                    response: AegisDecisionResponse::ChooseTargets { instance_ids },
                    ..
                } = &ir.intent
                {
                    let mut probe_entities = entities.clone();
                    probe_entities.absorb(ir);
                    return instance_ids.iter().any(|id| {
                        probe_entities.card_id_for(id).is_some_and(|cid| {
                            !all_matching_legal_candidates_suspended(game, pending, sel_mask, cid)
                        })
                    });
                }
                return false;
            }
            _ => return false,
        }
    }
    false
}

fn all_matching_legal_candidates_suspended(
    game: &Game,
    pending: &digimon_engine::selection::PendingSelection,
    sel_mask: &[f32],
    card_id: &str,
) -> bool {
    let actor = pending.selecting_player;
    let opp = game.next_clockwise(actor);
    let mut matched_any = false;
    for &aid in &pending.valid_action_ids {
        if aid == PASS || !is_legal(sel_mask, aid) {
            continue;
        }
        let perm = match pending.kind {
            SelectionKind::OwnField if (100..114).contains(&aid) => game
                .player(pending.zone_owner.unwrap_or(actor))
                .battle_area
                .get((aid - 100) as usize),
            SelectionKind::OppField if (100..114).contains(&aid) => game
                .player(pending.zone_owner.unwrap_or(opp))
                .battle_area
                .get((aid - 100) as usize),
            SelectionKind::AnyField if (ATTACK_START..ATTACK_END).contains(&aid) => {
                let (p_owner, slot) = decode_attack(aid);
                if p_owner < 2 {
                    game.player(p_owner as u8).battle_area.get(slot as usize)
                } else {
                    None
                }
            }
            _ => None,
        };
        let Some(p) = perm else {
            continue;
        };
        if !source_matches_target(p.top_card(), &game.card_data, card_id) {
            continue;
        }
        matched_any = true;
        if !p.is_suspended {
            return false;
        }
    }
    matched_any
}

fn all_legal_candidates_already_suspended(
    game: &Game,
    pending: &digimon_engine::selection::PendingSelection,
    sel_mask: &[f32],
) -> bool {
    if !matches!(
        pending.kind,
        SelectionKind::OwnField | SelectionKind::OppField | SelectionKind::AnyField
    ) {
        return false;
    }
    let pl = pending.prompt.to_ascii_lowercase();
    if !pl.contains("suspend") || pl.contains("unsuspend") {
        return false;
    }
    let actor = pending.selecting_player;
    let opp = game.next_clockwise(actor);
    let mut count = 0usize;
    for &aid in &pending.valid_action_ids {
        if aid == PASS || !is_legal(sel_mask, aid) {
            continue;
        }
        let perm = match pending.kind {
            SelectionKind::OwnField if (100..114).contains(&aid) => game
                .player(pending.zone_owner.unwrap_or(actor))
                .battle_area
                .get((aid - 100) as usize),
            SelectionKind::OppField if (100..114).contains(&aid) => game
                .player(pending.zone_owner.unwrap_or(opp))
                .battle_area
                .get((aid - 100) as usize),
            SelectionKind::AnyField if (ATTACK_START..ATTACK_END).contains(&aid) => {
                let (p_owner, slot) = decode_attack(aid);
                if p_owner < 2 {
                    game.player(p_owner as u8).battle_area.get(slot as usize)
                } else {
                    None
                }
            }
            _ => None,
        };
        let Some(p) = perm else {
            return false;
        };
        if !p.is_suspended {
            return false;
        }
        count += 1;
    }
    count > 0
}

fn all_legal_candidates_have_no_sources(
    game: &Game,
    pending: &digimon_engine::selection::PendingSelection,
    sel_mask: &[f32],
) -> bool {
    if !matches!(
        pending.kind,
        SelectionKind::OwnField | SelectionKind::OppField | SelectionKind::AnyField
    ) {
        return false;
    }
    let pl = pending.prompt.to_ascii_lowercase();
    if !pl.contains("trash") || !(pl.contains("digivolution card") || pl.contains("source")) {
        return false;
    }
    let actor = pending.selecting_player;
    let opp = game.next_clockwise(actor);
    let mut count = 0usize;
    for &aid in &pending.valid_action_ids {
        if aid == PASS || !is_legal(sel_mask, aid) {
            continue;
        }
        let target_info = match pending.kind {
            SelectionKind::OwnField if (100..114).contains(&aid) => {
                let owner = pending.zone_owner.unwrap_or(actor);
                let idx = (aid - 100) as usize;
                game.player(owner)
                    .battle_area
                    .get(idx)
                    .map(|p| (owner, idx as u8, p))
            }
            SelectionKind::OppField if (100..114).contains(&aid) => {
                let owner = pending.zone_owner.unwrap_or(opp);
                let idx = (aid - 100) as usize;
                game.player(owner)
                    .battle_area
                    .get(idx)
                    .map(|p| (owner, idx as u8, p))
            }
            SelectionKind::AnyField if (ATTACK_START..ATTACK_END).contains(&aid) => {
                let (p_owner, slot) = decode_attack(aid);
                if p_owner < 2 {
                    let owner = p_owner as u8;
                    game.player(owner)
                        .battle_area
                        .get(slot as usize)
                        .map(|p| (owner, slot as u8, p))
                } else {
                    None
                }
            }
            _ => None,
        };
        let Some((owner, index, p)) = target_info else {
            return false;
        };
        let handle = digimon_engine::permanent::PermanentHandle { player: owner, index };
        let trash_blocked = !game.effect_can_affect_from(handle, actor, pending.source_kind, None)
            || game.modifiers.blocks_effect_from(
                handle,
                digimon_engine::enums::ModifierType::ImmuneFromStackTrashing,
                actor,
            );
        if p.card_sources.len() > 1 && !trash_blocked {
            return false;
        }
        count += 1;
    }
    count > 0
}

fn is_optional_min2_multipick(
    game: &Game,
    pending: &digimon_engine::selection::PendingSelection,
) -> bool {
    matches!(
        pending.kind,
        SelectionKind::CountCappedMultiSelect { min, picked, .. } if min >= 2 && picked == 0
    ) || (game.current_phase == GamePhase::SelectBudgeted
        && pending.is_optional
        && matches!(
            pending.kind,
            SelectionKind::OwnField | SelectionKind::OppField | SelectionKind::AnyField
        )
        && {
            let pl = pending.prompt.to_ascii_lowercase();
            !pl.contains("up to") && (pl.contains(" 2 ") || pl.contains(" 3 "))
        })
}

fn is_effect_attack_selection(pending: &digimon_engine::selection::PendingSelection) -> bool {
    matches!(pending.kind, SelectionKind::Target)
        && pending.prompt.to_ascii_lowercase().contains("attack")
}

fn resolve_optional_prompt(
    game: &Game,
    mask: &[f32],
    accept: bool,
    card_id_hint: Option<&str>,
) -> Result<u16, String> {
    if !accept {
        if is_legal(mask, PASS) {
            return Ok(PASS);
        }
        if let Some(pending) = &game.pending_selection {
            if matches!(pending.kind, SelectionKind::EffectChoice) {
                if let Some(decline_id) = find_decline_effect_choice(pending, mask) {
                    return Ok(decline_id);
                }
            }
        }
        return Err("decline (PASS) not legal for optional prompt".to_string());
    }
    let Some(pending) = &game.pending_selection else {
        return Err("no non-decline legal action for optional prompt".to_string());
    };
    if is_effect_attack_selection(pending)
        || (matches!(pending.kind, SelectionKind::OwnField)
            && pending.prompt.to_ascii_lowercase().contains("attack")
            && card_id_hint.is_some_and(|cid| !pending_source_card_matches(game, pending, cid)))
    {
        return Err(format!(
            "optional accept not valid for effect-attack selection {:?} (prompt={})",
            pending.kind, pending.prompt
        ));
    }
    if matches!(
        pending.kind,
        SelectionKind::OrderedPermutation { .. }
            | SelectionKind::Reveal
            | SelectionKind::RevealBucket { .. }
    ) {
        return Err(format!(
            "optional accept not valid for reveal/ordering selection {:?} (prompt={})",
            pending.kind, pending.prompt
        ));
    }
    if matches!(
        pending.kind,
        SelectionKind::Replacement
            | SelectionKind::Hand
            | SelectionKind::Trash
            | SelectionKind::UnionZone { .. }
            | SelectionKind::CountCappedMultiSelect { .. }
            | SelectionKind::DpBudget { .. }
            | SelectionKind::PlayCostBudget { .. }
            | SelectionKind::SourceMulti { .. }
    ) {
        if let Some(cid) = card_id_hint {
            if !pending_source_card_matches(game, pending, cid) {
                return Err(format!(
                    "optional accept card {cid} does not match {:?} source",
                    pending.kind
                ));
            }
        }
    }
    if let (Some(cid), Some(choices)) = (card_id_hint, &pending.effect_choices) {
        let has_source_cards = choices.iter().any(|c| c.source_card.is_some());
        if let Some(entry) = choices.iter().find(|c| {
            c.action_id != PASS
                && is_legal(mask, c.action_id)
                && c.source_card
                    .and_then(|h| game.card_data_for_handle(h))
                    .is_some_and(|cd| card_matches_target(cd, cid))
        }) {
            return Ok(entry.action_id);
        }
        let is_before_pay_cost = pending.is_optional
            && is_legal(mask, PASS)
            && !choices.is_empty()
            && choices.iter().all(|c| {
                c.timing == Some(digimon_engine::enums::EffectTiming::BeforePayCost)
            });
        if (matches!(pending.kind, SelectionKind::TriggerOrder) || is_before_pay_cost)
            && has_source_cards
        {
            let entries: Vec<String> = choices
                .iter()
                .map(|c| {
                    let c_cid = c
                        .source_card
                        .and_then(|h| game.card_data_for_handle(h))
                        .map(|d| d.card_id.as_str())
                        .unwrap_or("?");
                    format!("{}:{}", c.action_id, c_cid)
                })
                .collect();
            return Err(format!(
                "optional accept card {cid} does not match any {:?} entry [{}]",
                pending.kind,
                entries.join(", ")
            ));
        }
    }
    if let Some(cid) = card_id_hint {
        if matches!(
            pending.kind,
            SelectionKind::OwnField | SelectionKind::OppField | SelectionKind::AnyField
        ) {
            if let Ok(matched) = match_selection_card(game, mask, cid) {
                return Ok(matched);
            }
        }
    }
    if let Some(&id) = pending
        .valid_action_ids
        .iter()
        .find(|&&id| id != PASS && is_legal(mask, id))
    {
        return Ok(id);
    }
    Err("no non-decline legal action for optional prompt".to_string())
}

fn push_plan_front(plan_queue: &mut VecDeque<PendingPlanStep>, steps: Vec<PendingPlanStep>) {
    for step in steps.into_iter().rev() {
        plan_queue.push_front(step);
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn resolve_decision_response(
    game: &Game,
    mask: &[f32],
    response: &AegisDecisionResponse,
    card_id_hint: Option<&str>,
    target_host_hint: Option<&str>,
    trashed_card_ids: Option<&[String]>,
    entities: &EntityMap,
    plan_queue: &mut VecDeque<PendingPlanStep>,
) -> Result<u16, String> {
    resolve_decision_response_with_zone(
        game,
        mask,
        response,
        card_id_hint,
        target_host_hint,
        trashed_card_ids,
        None,
        entities,
        plan_queue,
    )
}

#[allow(clippy::too_many_arguments)]
fn resolve_decision_response_with_zone(
    game: &Game,
    mask: &[f32],
    response: &AegisDecisionResponse,
    card_id_hint: Option<&str>,
    target_host_hint: Option<&str>,
    trashed_card_ids: Option<&[String]>,
    from_zone: Option<&str>,
    entities: &EntityMap,
    plan_queue: &mut VecDeque<PendingPlanStep>,
) -> Result<u16, String> {
    match response {
        AegisDecisionResponse::Optional { accept } => {
            let action = resolve_optional_prompt(game, mask, *accept, card_id_hint)?;
            if *accept {
                if let Some(pending) = &game.pending_selection {
                    if matches!(pending.kind, SelectionKind::TriggerOrder) {
                        let chosen_is_optional = pending
                            .effect_choices
                            .as_ref()
                            .and_then(|cs| cs.iter().find(|c| c.action_id == action))
                            .is_some_and(|c| c.is_optional);
                        if chosen_is_optional {
                            plan_queue.push_front(PendingPlanStep::AcceptReplacement);
                        }
                    } else if matches!(pending.kind, SelectionKind::Replacement) && action != PASS {
                        let src_cid = game
                            .card_data_for_handle(pending.source_card)
                            .map(|d| d.card_id.clone());
                        // Accepting a Replacement gate may immediately open that replacement's
                        // inner payment EffectChoice + single-candidate card/source picker
                        // (e.g. BT27-068 "Return a digivolution card" -> unique EX13-061).
                        push_plan_front(
                            plan_queue,
                            vec![
                                PendingPlanStep::CompleteAcceptedReplacement(src_cid.clone()),
                                PendingPlanStep::CompleteAcceptedReplacement(src_cid),
                            ],
                        );
                    }
                }
            }
            Ok(action)
        }

        AegisDecisionResponse::OrderTriggers {
            order,
            optional_answers,
        } => {
            if order.is_empty() {
                return Err("orderTriggers response has empty order".to_string());
            }
            let first = &order[0];
            if !order_triggers_matches_optional_pending(game, mask, order, entities) {
                return Err("orderTriggers entries do not match any optional TriggerOrder choice".to_string());
            }
            let chosen = match_trigger_choice(
                game,
                mask,
                first,
                entities.card_id_for(first),
                false,
                None,
                None,
            )?;
            // Queue any optional preset for order[0], then queue remaining triggers
            if let Some(&preset) = optional_answers.get(first) {
                plan_queue.push_back(PendingPlanStep::OptionalAnswer(preset));
            }
            for key in order.iter().skip(1) {
                plan_queue.push_back(PendingPlanStep::TriggerKey {
                    trigger_key: key.clone(),
                    card_id_hint: entities.card_id_for(key).map(str::to_string),
                    optional_preset: optional_answers.get(key).copied(),
                });
            }
            Ok(chosen)
        }

        AegisDecisionResponse::ChooseTargets { instance_ids }
        | AegisDecisionResponse::SelectCards { instance_ids } => {
            if instance_ids.is_empty() {
                return if is_legal(mask, PASS) {
                    Ok(PASS)
                } else {
                    Err("empty target/card selection but PASS is not legal".to_string())
                };
            }
            let first_cid = entities
                .card_id_for(&instance_ids[0])
                .ok_or_else(|| format!("unresolved selection entity {}", instance_ids[0]))?;
            let is_multipick_prompt = match game.pending_selection.as_ref().map(|p| &p.kind) {
                Some(SelectionKind::CountCappedMultiSelect {
                    min, max, picked, ..
                }) => {
                    *min < *max && (*picked as usize + instance_ids.len()) < *max as usize
                }
                Some(SelectionKind::SourceMulti { min, max, picked }) => {
                    *min < *max && (*picked as usize + instance_ids.len()) < *max as usize
                }
                Some(SelectionKind::DpBudget { .. } | SelectionKind::PlayCostBudget { .. }) => true,
                _ => instance_ids.len() > 1,
            };
            // Effect-initiated digivolve ("1 of your Digimon may digivolve into X") asks
            // for the host permanent FIRST (OwnField/AnyField) and then the evolution card
            // (X), whereas Aegis emits only one `digivolved` event carrying both IDs.
            if let Some(pending) = &game.pending_selection {
                if matches!(pending.kind, SelectionKind::EffectChoice) {
                    if let Some(src_cids) = trashed_card_ids.filter(|s| !s.is_empty()) {
                        let cid_refs: Vec<&str> = src_cids.iter().map(String::as_str).collect();
                        if let Some(action_id) =
                            match_effect_choice_by_card_ids(game, pending, mask, &cid_refs)
                        {
                            return Ok(action_id);
                        }
                    }
                }
                if matches!(
                    pending.kind,
                    SelectionKind::Material
                        | SelectionKind::SourceMulti { .. }
                        | SelectionKind::UnionZone { .. }
                        | SelectionKind::Trash
                ) {
                    if let Some(src_cids) = trashed_card_ids.filter(|s| !s.is_empty()) {
                        let preferred_zone = from_zone.or(Some("source"));
                        if let Ok(first_action) =
                            match_selection_card_in_zone(game, mask, &src_cids[0], preferred_zone)
                        {
                            let mut front_steps = Vec::new();
                            for cid_rest in src_cids.iter().skip(1) {
                                front_steps.push(PendingPlanStep::TargetCardInZone {
                                    card_id: cid_rest.clone(),
                                    from_zone: Some(
                                        preferred_zone.unwrap_or("source").to_string(),
                                    ),
                                });
                            }
                            let needs_optional_stop = match pending.kind {
                                SelectionKind::SourceMulti { min, max, picked } => {
                                    min < max && (picked as usize + src_cids.len()) < max as usize
                                }
                                _ => is_multipick_prompt,
                            };
                            if needs_optional_stop {
                                front_steps.push(PendingPlanStep::DeclineIfOptional);
                            }
                            push_plan_front(plan_queue, front_steps);
                            return Ok(first_action);
                        }
                    }
                }
                if matches!(
                    pending.kind,
                    SelectionKind::OwnField | SelectionKind::OppField | SelectionKind::AnyField
                ) {
                    let sel_actor = pending.selecting_player;
                    let opp = game.next_clockwise(sel_actor);
                    let perm_bound_action = match pending.kind {
                        SelectionKind::OwnField => {
                            let target_player = pending.zone_owner.unwrap_or(sel_actor);
                            // When trashing a card from under a permanent (e.g. two identical
                            // `ST23-13` Tamers where `perm-4` holds `ST23-15` and `perm-12`
                            // holds `BT25-035`), prefer the legal permanent whose digivolution
                            // stack actually holds `trashed_card_ids[0]`.
                            let source_matched = trashed_card_ids
                                .and_then(|s| s.first())
                                .and_then(|src_cid| {
                                    let ba = &game.player(target_player).battle_area;
                                    pending
                                        .valid_action_ids
                                        .iter()
                                        .copied()
                                        .find(|&aid| {
                                            (100..114).contains(&aid)
                                                && is_legal(mask, aid)
                                                && ba.get((aid - 100) as usize).is_some_and(|p| {
                                                    source_matches_target(
                                                        p.top_card(),
                                                        &game.card_data,
                                                        first_cid,
                                                    ) && p.card_sources.len() > 1
                                                        && source_matches_target(
                                                            &p.card_sources[0],
                                                            &game.card_data,
                                                            src_cid,
                                                        )
                                                })
                                        })
                                        .or_else(|| {
                                            pending.valid_action_ids.iter().copied().find(|&aid| {
                                                (100..114).contains(&aid)
                                                    && is_legal(mask, aid)
                                                    && ba.get((aid - 100) as usize).is_some_and(
                                                        |p| {
                                                            source_matches_target(
                                                                p.top_card(),
                                                                &game.card_data,
                                                                first_cid,
                                                            ) && p.card_sources.len() > 1
                                                                && p.card_sources
                                                                    [..p.card_sources.len() - 1]
                                                                    .iter()
                                                                    .any(|c| {
                                                                        source_matches_target(
                                                                            c,
                                                                            &game.card_data,
                                                                            src_cid,
                                                                        )
                                                                    })
                                                        },
                                                    )
                                            })
                                        })
                                });
                            source_matched.or_else(|| {
                                find_field_slot_for_perm(
                                    game,
                                    entities,
                                    target_player,
                                    &instance_ids[0],
                                    first_cid,
                                )
                                .map(|s| 100 + s)
                                .filter(|&aid| {
                                    pending.valid_action_ids.contains(&aid) && is_legal(mask, aid)
                                })
                            })
                        }
                        SelectionKind::OppField => {
                            let target_player = pending.zone_owner.unwrap_or(opp);
                            find_field_slot_for_perm(
                                game,
                                entities,
                                target_player,
                                &instance_ids[0],
                                first_cid,
                            )
                            .map(|s| 100 + s)
                            .filter(|&aid| {
                                pending.valid_action_ids.contains(&aid) && is_legal(mask, aid)
                            })
                        }
                        SelectionKind::AnyField => find_field_slot_for_perm(
                            game,
                            entities,
                            sel_actor,
                            &instance_ids[0],
                            first_cid,
                        )
                        .map(|s| encode_attack(u16::from(sel_actor), s))
                        .filter(|&aid| {
                            pending.valid_action_ids.contains(&aid) && is_legal(mask, aid)
                        })
                        .or_else(|| {
                            find_field_slot_for_perm(
                                game,
                                entities,
                                opp,
                                &instance_ids[0],
                                first_cid,
                            )
                            .map(|s| encode_attack(u16::from(opp), s))
                            .filter(|&aid| {
                                pending.valid_action_ids.contains(&aid) && is_legal(mask, aid)
                            })
                        }),
                        _ => None,
                    };
                    if let Ok(id) = perm_bound_action
                        .ok_or_else(String::new)
                        .or_else(|_| match_selection_card(game, mask, first_cid))
                    {
                        let mut front_steps = Vec::new();
                        if let Some(src_cids) = trashed_card_ids.filter(|s| !s.is_empty()) {
                            let pl = pending.prompt.to_ascii_lowercase();
                            let auto_trashed_first = matches!(pending.kind, SelectionKind::OwnField)
                                && pl.contains("trash")
                                && (pl.contains("under")
                                    || pl.contains("face-down")
                                    || pl.contains("source")
                                    || pl.contains("digivolution"));
                            let start_idx = usize::from(auto_trashed_first);
                            for cid in src_cids.iter().skip(start_idx) {
                                front_steps.push(PendingPlanStep::TrashedSourceCardId {
                                    card_id: cid.clone(),
                                    preferred_action: Some(id),
                                });
                            }
                        }
                        for id_rest in instance_ids.iter().skip(1) {
                            if let Some(cid) = entities.card_id_for(id_rest) {
                                front_steps.push(PendingPlanStep::TargetCardId(cid.to_string()));
                            }
                        }
                        if is_multipick_prompt {
                            front_steps.push(PendingPlanStep::DeclineIfOptional);
                        }
                        if !front_steps.is_empty() {
                            push_plan_front(plan_queue, front_steps);
                        }
                        return Ok(id);
                    }
                    if matches!(pending.kind, SelectionKind::OwnField)
                        && from_zone.is_some_and(|z| {
                            let zl = z.to_ascii_lowercase();
                            zl.contains("digivolution") || zl.contains("source")
                        })
                    {
                        let target_player = pending.zone_owner.unwrap_or(sel_actor);
                        let ba = &game.player(target_player).battle_area;
                        if let Some(carrier_aid) = pending
                            .valid_action_ids
                            .iter()
                            .copied()
                            .find(|&aid| {
                                (100..114).contains(&aid)
                                    && is_legal(mask, aid)
                                    && ba.get((aid - 100) as usize).is_some_and(|p| {
                                        p.card_sources.len() > 1
                                            && p.card_sources[..p.card_sources.len() - 1]
                                                .iter()
                                                .any(|c| {
                                                    source_matches_target(
                                                        c,
                                                        &game.card_data,
                                                        first_cid,
                                                    )
                                                })
                                    })
                            })
                        {
                            plan_queue.push_front(PendingPlanStep::TargetCardInZone {
                                card_id: first_cid.to_string(),
                                from_zone: Some("digivolutionCards".to_string()),
                            });
                            return Ok(carrier_aid);
                        }
                    }
                    if matches!(pending.kind, SelectionKind::OwnField)
                        && pending.prompt.to_ascii_lowercase().contains("dna")
                        && from_zone == Some("hand")
                    {
                        if let Some(partner_action) = pending
                            .valid_action_ids
                            .iter()
                            .copied()
                            .find(|&id| id != PASS && is_legal(mask, id))
                        {
                            let mut steps = Vec::new();
                            for id_all in instance_ids {
                                if let Some(cid) = entities.card_id_for(id_all) {
                                    steps.push(PendingPlanStep::TargetCardInZone {
                                        card_id: cid.to_string(),
                                        from_zone: Some("hand".to_string()),
                                    });
                                }
                            }
                            push_plan_front(plan_queue, steps);
                            return Ok(partner_action);
                        }
                    }
                    if let Some(host_cid) = target_host_hint {
                        if pending.prompt.to_ascii_lowercase().contains("digivolv") {
                            if let Ok(host_action) = match_selection_card(game, mask, host_cid) {
                                let mut steps = Vec::new();
                                for id_all in instance_ids {
                                    if let Some(cid) = entities.card_id_for(id_all) {
                                        if let Some(fz) = from_zone {
                                            steps.push(PendingPlanStep::TargetCardInZone {
                                                card_id: cid.to_string(),
                                                from_zone: Some(fz.to_string()),
                                            });
                                        } else {
                                            steps.push(PendingPlanStep::TargetCardId(
                                                cid.to_string(),
                                            ));
                                        }
                                    }
                                }
                                if is_multipick_prompt {
                                    steps.push(PendingPlanStep::DeclineIfOptional);
                                }
                                push_plan_front(plan_queue, steps);
                                return Ok(host_action);
                            }
                        }
                    }
                }
            }
            let first_action = match_selection_card_in_zone(game, mask, first_cid, from_zone)?;
            let mut front_steps = Vec::new();
            for id in instance_ids.iter().skip(1) {
                if let Some(cid) = entities.card_id_for(id) {
                    front_steps.push(PendingPlanStep::TargetCardInZone {
                        card_id: cid.to_string(),
                        from_zone: from_zone.map(str::to_string),
                    });
                }
            }
            if is_multipick_prompt {
                front_steps.push(PendingPlanStep::DeclineIfOptional);
            }
            if !front_steps.is_empty() {
                push_plan_front(plan_queue, front_steps);
            }
            Ok(first_action)
        }

        AegisDecisionResponse::ChooseOption { option_index } => {
            if let Some(pending) = &game.pending_selection {
                if !matches!(pending.kind, SelectionKind::EffectChoice) {
                    return Err(format!(
                        "chooseOption index {option_index} not valid for {:?} selection (prompt={})",
                        pending.kind, pending.prompt
                    ));
                }
                if let Some(&action_id) = pending.valid_action_ids.get(*option_index) {
                    if is_legal(mask, action_id) {
                        return Ok(action_id);
                    }
                }
            }
            Err(format!("chooseOption index {option_index} not legal"))
        }

        AegisDecisionResponse::OrderCards { order, .. } => {
            if order.is_empty() {
                return Err("orderCards has empty order".to_string());
            }
            if !game
                .pending_selection
                .as_ref()
                .is_some_and(|p| matches!(p.kind, SelectionKind::OrderedPermutation { .. }))
            {
                return Err(format!(
                    "orderCards requires OrderedPermutation selection, got {:?}",
                    game.pending_selection.as_ref().map(|p| &p.kind)
                ));
            }
            let first_cid = entities
                .card_id_for(&order[0])
                .ok_or_else(|| format!("unresolved orderCards entity {}", order[0]))?;
            let mut steps = Vec::new();
            for id in order.iter().skip(1) {
                if let Some(cid) = entities.card_id_for(id) {
                    steps.push(PendingPlanStep::TargetCardId(cid.to_string()));
                }
            }
            push_plan_front(plan_queue, steps);
            match_selection_card(game, mask, first_cid)
        }
    }
}

fn order_triggers_matches_optional_pending(
    game: &Game,
    mask: &[f32],
    order: &[String],
    entities: &EntityMap,
) -> bool {
    let Some(pending) = &game.pending_selection else {
        return true;
    };
    if !matches!(pending.kind, SelectionKind::TriggerOrder) || !pending.is_optional {
        return true;
    }
    let Some(choices) = &pending.effect_choices else {
        return true;
    };
    if !choices.iter().any(|c| c.source_card.is_some()) {
        return true;
    }
    order.iter().any(|k| {
        let Some(cid) = entities.card_id_for(k) else {
            return true;
        };
        choices.iter().any(|c| {
            c.action_id != PASS
                && is_legal(mask, c.action_id)
                && c.source_card
                    .is_some_and(|h| card_handle_matches_target_or_host(game, h, cid))
        })
    })
}

fn match_trigger_choice(
    game: &Game,
    mask: &[f32],
    trigger_key: &str,
    card_id_hint: Option<&str>,
    strict: bool,
    preferred_ordinal: Option<usize>,
    preferred_keyword: Option<&str>,
) -> Result<u16, String> {
    let pending = game
        .pending_selection
        .as_ref()
        .ok_or_else(|| "no pending selection for orderTriggers".to_string())?;
    let is_trigger_like = matches!(pending.kind, SelectionKind::TriggerOrder)
        || (matches!(pending.kind, SelectionKind::EffectChoice)
            && pending
                .prompt
                .to_ascii_lowercase()
                .contains("choose an effect"));
    if !is_trigger_like {
        return Err(format!(
            "orderTriggers requires TriggerOrder selection, got {:?} (prompt={})",
            pending.kind, pending.prompt
        ));
    }
    let choice_matches_kw = |c: &digimon_engine::selection::EffectChoiceEntry, kw: &str| {
        c.keyword
            .is_some_and(|k| format!("{k:?}").to_ascii_lowercase() == kw)
            || c.label.to_ascii_lowercase().contains(kw)
    };
    if let Some(choices) = &pending.effect_choices {
        if let Some(cid) = card_id_hint {
            let direct_matching: Vec<_> = choices
                .iter()
                .filter(|c| {
                    is_legal(mask, c.action_id)
                        && c.source_card
                            .and_then(|h| game.card_data_for_handle(h))
                            .is_some_and(|cd| card_matches_target(cd, cid))
                })
                .collect();
            let inherited_matching: Vec<_> = choices
                .iter()
                .filter(|c| {
                    is_legal(mask, c.action_id)
                        && c.source_card.is_some_and(|h| {
                            !game
                                .card_data_for_handle(h)
                                .is_some_and(|cd| card_matches_target(cd, cid))
                                && handle_host_top_card_matches(game, h, cid)
                        })
                })
                .collect();
            if let Some(kw) = preferred_keyword {
                if let Some(entry) = direct_matching
                    .iter()
                    .chain(inherited_matching.iter())
                    .find(|c| choice_matches_kw(c, kw))
                {
                    return Ok(entry.action_id);
                }
            }
            if !direct_matching.is_empty() {
                if let Some(ord) = preferred_ordinal {
                    if let Some(entry) = direct_matching.get(ord) {
                        return Ok(entry.action_id);
                    }
                }
                return Ok(direct_matching[0].action_id);
            }
            if !inherited_matching.is_empty() {
                if let Some(ord) = preferred_ordinal {
                    if let Some(entry) = inherited_matching.get(ord) {
                        return Ok(entry.action_id);
                    }
                }
                return Ok(inherited_matching[0].action_id);
            }
            if let Some(kw) = preferred_keyword {
                if let Some(entry) = choices
                    .iter()
                    .find(|c| is_legal(mask, c.action_id) && choice_matches_kw(c, kw))
                {
                    return Ok(entry.action_id);
                }
            }
        }
        if !strict {
            if let Some(entry) = choices.iter().find(|c| is_legal(mask, c.action_id)) {
                return Ok(entry.action_id);
            }
        }
    }
    let choice_desc: Vec<String> = pending
        .effect_choices
        .as_ref()
        .map(|cs| {
            cs.iter()
                .map(|c| {
                    let cid = c
                        .source_card
                        .and_then(|h| game.card_data_for_handle(h))
                        .map(|d| d.card_id.as_str())
                        .unwrap_or("?");
                    format!("{}:{}:{}", c.action_id, cid, is_legal(mask, c.action_id))
                })
                .collect()
        })
        .unwrap_or_default();
    Err(format!(
        "could not match trigger_key {trigger_key} to pending effectChoices (kind={:?}, prompt={}, sel_player={}, choices=[{}])",
        pending.kind,
        pending.prompt,
        pending.selecting_player,
        choice_desc.join(", ")
    ))
}

fn normalize_alnum_fold(s: &str) -> String {
    s.chars()
        .filter_map(|c| {
            let mapped = match c {
                'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
                'á' | 'à' | 'â' | 'ä' | 'Á' | 'À' | 'Â' | 'Ä' => 'a',
                'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'i',
                'ó' | 'ò' | 'ô' | 'ö' | 'Ó' | 'Ò' | 'Ô' | 'Ö' => 'o',
                'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => 'u',
                _ => c,
            };
            if mapped.is_ascii_alphanumeric() {
                Some(mapped.to_ascii_lowercase())
            } else {
                None
            }
        })
        .collect()
}

fn matches_id_or_token_name(card_id: &str, card_name: &str, target_id: &str) -> bool {
    if card_id == target_id {
        return true;
    }
    if target_id.starts_with("TOKEN-") {
        let stripped = target_id
            .strip_prefix("TOKEN-")
            .unwrap_or(target_id)
            .strip_suffix("-Token")
            .unwrap_or(target_id);
        let want_raw = normalize_alnum_fold(stripped);
        let want = want_raw.strip_suffix("token").unwrap_or(&want_raw);
        let have_raw = normalize_alnum_fold(card_name);
        let have = have_raw.strip_suffix("token").unwrap_or(&have_raw);
        return !want.is_empty() && (have_raw == want_raw || have == want);
    }
    false
}

fn source_matches_target(
    src: &digimon_engine::card_source::CardSource,
    card_data: &[CardData],
    target_id: &str,
) -> bool {
    matches_id_or_token_name(src.card_id(card_data), src.card_name(card_data), target_id)
}

fn card_matches_target(cd: &CardData, target_id: &str) -> bool {
    matches_id_or_token_name(&cd.card_id, &cd.card_name, target_id)
}

fn action_matches_preferred_zone(
    exp: &digimon_engine::action::explain::ActionExplanation,
    action_id: u16,
    preferred_zone: &str,
) -> bool {
    use digimon_engine::action::explain::ActionZone;
    let fz = preferred_zone.to_ascii_lowercase();
    let exp_zone = exp.source_zone.or(exp.target_zone);
    if fz.contains("trash") {
        exp_zone == Some(ActionZone::Trash)
            || (TRASH_EFFECT_START..TRASH_EFFECT_END).contains(&action_id)
    } else if fz.contains("hand") {
        exp_zone == Some(ActionZone::Hand) || (PLAY_HAND_START..PLAY_HAND_END).contains(&action_id)
    } else if fz.contains("digivolution") || fz.contains("source") {
        exp_zone == Some(ActionZone::Source)
            || (SOURCE_SELECT_START..SOURCE_SELECT_END).contains(&action_id)
            || (BREEDING_SOURCE_SELECT_START..BREEDING_SOURCE_SELECT_END).contains(&action_id)
    } else if fz.contains("security") {
        exp_zone == Some(ActionZone::Security)
            || (SEL_MY_SECURITY_START..SEL_MY_SECURITY_END).contains(&action_id)
            || (SEL_OPP_SECURITY_START..SEL_OPP_SECURITY_END).contains(&action_id)
    } else {
        false
    }
}

fn match_selection_card(game: &Game, mask: &[f32], card_id: &str) -> Result<u16, String> {
    match_selection_card_in_zone(game, mask, card_id, None)
}

fn match_selection_card_in_zone(
    game: &Game,
    mask: &[f32],
    card_id: &str,
    preferred_zone: Option<&str>,
) -> Result<u16, String> {
    let pending = game
        .pending_selection
        .as_ref()
        .ok_or_else(|| format!("no pending selection for card {card_id}"))?;
    let actor = pending.selecting_player;
    if matches!(pending.kind, SelectionKind::TriggerOrder) {
        let sel_mask = build_action_mask(game, actor);
        return Err(format!(
            "cannot match card {card_id} against TriggerOrder selection (prompt={}, raw_valid={:?}, optional={}, sel_player={}, sel_pass={})",
            pending.prompt,
            pending.valid_action_ids,
            pending.is_optional,
            actor,
            is_legal(&sel_mask, PASS)
        ));
    }
    let zone_owner = pending.zone_owner.unwrap_or(actor);
    let opp = game.next_clockwise(actor);
    let mut sample_valid: Vec<String> = Vec::new();
    let mut first_any_match: Option<u16> = None;

    for &action_id in &pending.valid_action_ids {
        if action_id == PASS || !is_legal(mask, action_id) {
            continue;
        }
        // 1. Owned physical card choice or action explanation card_id
        let exp = digimon_engine::action::explain::explain_action(game, actor, action_id);
        if sample_valid.len() < 6 {
            let label = if let Some(cid) = exp.card_id.as_deref() {
                cid.to_string()
            } else if matches!(pending.kind, SelectionKind::OrderedPermutation { .. })
                && (SEL_REVEAL_START..SEL_REVEAL_END).contains(&action_id)
            {
                let idx = (action_id - SEL_REVEAL_START) as usize;
                digimon_engine::runners::selection_resolve::permutation_remaining_ids(game)
                    .and_then(|rem| rem.get(idx).cloned())
                    .or_else(|| {
                        game.revealed_cards
                            .get(idx)
                            .map(|c| c.card_id(&game.card_data).to_string())
                    })
                    .unwrap_or_else(|| "?".to_string())
            } else if matches!(
                pending.kind,
                SelectionKind::Reveal | SelectionKind::RevealBucket { .. }
            ) && (SEL_REVEAL_START..SEL_REVEAL_END).contains(&action_id)
            {
                game.revealed_cards
                    .get((action_id - SEL_REVEAL_START) as usize)
                    .map(|c| c.card_id(&game.card_data).to_string())
                    .unwrap_or_else(|| "?".to_string())
            } else if (TRASH_EFFECT_START..TRASH_EFFECT_END).contains(&action_id) {
                game.player(zone_owner)
                    .trash
                    .get((action_id - TRASH_EFFECT_START) as usize)
                    .map(|c| c.card_id(&game.card_data).to_string())
                    .unwrap_or_else(|| "?".to_string())
            } else if (PLAY_HAND_START..PLAY_HAND_END).contains(&action_id) {
                game.player(zone_owner)
                    .hand
                    .get((action_id - PLAY_HAND_START) as usize)
                    .map(|c| c.card_id(&game.card_data).to_string())
                    .unwrap_or_else(|| "?".to_string())
            } else {
                "?".to_string()
            };
            sample_valid.push(format!("{action_id}:{label}"));
        }
        if exp.card_id.as_deref() == Some(card_id) {
            if let Some(fz) = preferred_zone {
                if action_matches_preferred_zone(&exp, action_id, fz) {
                    return Ok(action_id);
                }
                if first_any_match.is_none() {
                    first_any_match = Some(action_id);
                }
                continue;
            }
            return Ok(action_id);
        }

        // 2. Legacy selection range resolution by SelectionKind & action ID band
        let matched = match pending.kind {
            SelectionKind::Reveal | SelectionKind::RevealBucket { .. } => {
                (SEL_REVEAL_START..SEL_REVEAL_END).contains(&action_id)
                    && game
                        .revealed_cards
                        .get((action_id - SEL_REVEAL_START) as usize)
                        .is_some_and(|c| source_matches_target(c, &game.card_data, card_id))
            }
            SelectionKind::OrderedPermutation { .. } => {
                if (SEL_REVEAL_START..SEL_REVEAL_END).contains(&action_id) {
                    let idx = (action_id - SEL_REVEAL_START) as usize;
                    if let Some(rem) =
                        digimon_engine::runners::selection_resolve::permutation_remaining_ids(game)
                    {
                        rem.get(idx).is_some_and(|cid| {
                            cid == card_id || matches_id_or_token_name(cid, cid, card_id)
                        })
                    } else {
                        game.revealed_cards
                            .get(idx)
                            .is_some_and(|c| source_matches_target(c, &game.card_data, card_id))
                    }
                } else {
                    false
                }
            }
            SelectionKind::Hand => {
                ((PLAY_HAND_START..PLAY_HAND_END).contains(&action_id)
                    && game
                        .player(zone_owner)
                        .hand
                        .get((action_id - PLAY_HAND_START) as usize)
                        .is_some_and(|c| source_matches_target(c, &game.card_data, card_id)))
                    || ((TRASH_EFFECT_START..TRASH_EFFECT_END).contains(&action_id)
                        && game
                            .player(zone_owner)
                            .trash
                            .get((action_id - TRASH_EFFECT_START) as usize)
                            .is_some_and(|c| source_matches_target(c, &game.card_data, card_id)))
                    || (game.current_phase == GamePhase::CounterTiming
                        && (100..114).contains(&action_id)
                        && game
                            .player(zone_owner)
                            .battle_area
                            .get((action_id - 100) as usize)
                            .is_some_and(|p| {
                                source_matches_target(p.top_card(), &game.card_data, card_id)
                            }))
            }
            SelectionKind::Trash => {
                (TRASH_EFFECT_START..TRASH_EFFECT_END).contains(&action_id)
                    && game
                        .player(zone_owner)
                        .trash
                        .get((action_id - TRASH_EFFECT_START) as usize)
                        .is_some_and(|c| source_matches_target(c, &game.card_data, card_id))
            }
            SelectionKind::UnionZone { .. }
            | SelectionKind::CountCappedMultiSelect { .. }
            | SelectionKind::DpBudget { .. }
            | SelectionKind::PlayCostBudget { .. } => {
                if (PLAY_HAND_START..PLAY_HAND_END).contains(&action_id) {
                    game.player(zone_owner)
                        .hand
                        .get((action_id - PLAY_HAND_START) as usize)
                        .is_some_and(|c| source_matches_target(c, &game.card_data, card_id))
                } else if (TRASH_EFFECT_START..TRASH_EFFECT_END).contains(&action_id) {
                    game.player(zone_owner)
                        .trash
                        .get((action_id - TRASH_EFFECT_START) as usize)
                        .is_some_and(|c| source_matches_target(c, &game.card_data, card_id))
                } else if (SOURCE_SELECT_START..SOURCE_SELECT_END).contains(&action_id) {
                    let (slot, src_idx) = decode_source_select(action_id);
                    game.player(zone_owner)
                        .battle_area
                        .get(slot as usize)
                        .and_then(|p| p.card_sources.get(src_idx as usize))
                        .is_some_and(|c| source_matches_target(c, &game.card_data, card_id))
                } else if (BREEDING_SOURCE_SELECT_START..BREEDING_SOURCE_SELECT_END).contains(&action_id)
                {
                    let (owner, src_idx) = decode_breeding_source_select(action_id);
                    game.player(owner as u8)
                        .breeding_area
                        .as_ref()
                        .and_then(|p| p.card_sources.get(src_idx as usize))
                        .is_some_and(|c| source_matches_target(c, &game.card_data, card_id))
                } else if matches!(
                    pending.kind,
                    SelectionKind::CountCappedMultiSelect { .. }
                        | SelectionKind::DpBudget { .. }
                        | SelectionKind::PlayCostBudget { .. }
                ) && (100..114).contains(&action_id)
                {
                    let idx = (action_id - 100) as usize;
                    if let Some(owner) = pending.zone_owner {
                        game.player(owner)
                            .battle_area
                            .get(idx)
                            .is_some_and(|p| {
                                source_matches_target(p.top_card(), &game.card_data, card_id)
                            })
                    } else if pending.prompt.to_ascii_lowercase().contains("opponent") {
                        game.player(opp)
                            .battle_area
                            .get(idx)
                            .is_some_and(|p| {
                                source_matches_target(p.top_card(), &game.card_data, card_id)
                            })
                    } else {
                        game.player(actor)
                            .battle_area
                            .get(idx)
                            .is_some_and(|p| {
                                source_matches_target(p.top_card(), &game.card_data, card_id)
                            })
                            || game.player(opp).battle_area.get(idx).is_some_and(|p| {
                                source_matches_target(p.top_card(), &game.card_data, card_id)
                            })
                    }
                } else if matches!(
                    pending.kind,
                    SelectionKind::CountCappedMultiSelect { .. }
                        | SelectionKind::DpBudget { .. }
                        | SelectionKind::PlayCostBudget { .. }
                ) && (114..128).contains(&action_id)
                {
                    game.player(opp)
                        .battle_area
                        .get((action_id - 114) as usize)
                        .is_some_and(|p| source_matches_target(p.top_card(), &game.card_data, card_id))
                } else {
                    false
                }
            }
            SelectionKind::Security => {
                if (SEL_MY_SECURITY_START..SEL_MY_SECURITY_END).contains(&action_id) {
                    game.player(actor)
                        .security
                        .get((action_id - SEL_MY_SECURITY_START) as usize)
                        .is_some_and(|c| source_matches_target(c, &game.card_data, card_id))
                } else if (SEL_OPP_SECURITY_START..SEL_OPP_SECURITY_END).contains(&action_id) {
                    game.player(opp)
                        .security
                        .get((action_id - SEL_OPP_SECURITY_START) as usize)
                        .is_some_and(|c| source_matches_target(c, &game.card_data, card_id))
                } else {
                    false
                }
            }
            SelectionKind::AnyField => {
                if (ATTACK_START..ATTACK_END).contains(&action_id) {
                    let (p_owner, slot) = decode_attack(action_id);
                    (p_owner < 2)
                        && game
                            .player(p_owner as u8)
                            .battle_area
                            .get(slot as usize)
                            .is_some_and(|p| {
                                source_matches_target(p.top_card(), &game.card_data, card_id)
                            })
                } else {
                    false
                }
            }
            SelectionKind::OwnField | SelectionKind::OppField => {
                let target_player = match pending.kind {
                    SelectionKind::OwnField => pending.zone_owner.unwrap_or(actor),
                    SelectionKind::OppField => pending.zone_owner.unwrap_or(opp),
                    _ => actor,
                };
                if action_id == BREEDING_SELECTION_TARGET {
                    game.player(target_player)
                        .breeding_area
                        .as_ref()
                        .is_some_and(|p| source_matches_target(p.top_card(), &game.card_data, card_id))
                } else if (100..114).contains(&action_id) {
                    game.player(target_player)
                        .battle_area
                        .get((action_id - 100) as usize)
                        .is_some_and(|p| source_matches_target(p.top_card(), &game.card_data, card_id))
                } else if (114..128).contains(&action_id) {
                    game.player(opp)
                        .battle_area
                        .get((action_id - 114) as usize)
                        .is_some_and(|p| source_matches_target(p.top_card(), &game.card_data, card_id))
                } else {
                    false
                }
            }
            SelectionKind::Material | SelectionKind::SourceMulti { .. } => {
                if (SOURCE_SELECT_START..SOURCE_SELECT_END).contains(&action_id) {
                    let (slot, src_idx) = decode_source_select(action_id);
                    game.player(zone_owner)
                        .battle_area
                        .get(slot as usize)
                        .and_then(|p| p.card_sources.get(src_idx as usize))
                        .is_some_and(|c| source_matches_target(c, &game.card_data, card_id))
                } else if (BREEDING_SOURCE_SELECT_START..BREEDING_SOURCE_SELECT_END).contains(&action_id)
                {
                    let (owner, src_idx) = decode_breeding_source_select(action_id);
                    game.player(owner as u8)
                        .breeding_area
                        .as_ref()
                        .and_then(|p| p.card_sources.get(src_idx as usize))
                        .is_some_and(|c| source_matches_target(c, &game.card_data, card_id))
                } else if matches!(pending.kind, SelectionKind::Material)
                    && pending.prompt.to_ascii_lowercase().contains("dna")
                    && (0..14).contains(&action_id)
                {
                    game.player(zone_owner)
                        .battle_area
                        .get(action_id as usize)
                        .is_some_and(|p| source_matches_target(p.top_card(), &game.card_data, card_id))
                } else if matches!(pending.kind, SelectionKind::Material)
                    && (PLAY_HAND_START..PLAY_HAND_END).contains(&action_id)
                {
                    game.player(zone_owner)
                        .hand
                        .get((action_id - PLAY_HAND_START) as usize)
                        .is_some_and(|c| source_matches_target(c, &game.card_data, card_id))
                } else if matches!(pending.kind, SelectionKind::Material)
                    && (TRASH_EFFECT_START..TRASH_EFFECT_END).contains(&action_id)
                {
                    game.player(zone_owner)
                        .trash
                        .get((action_id - TRASH_EFFECT_START) as usize)
                        .is_some_and(|c| source_matches_target(c, &game.card_data, card_id))
                } else if matches!(pending.kind, SelectionKind::Material)
                    && (100..114).contains(&action_id)
                {
                    game.player(zone_owner)
                        .battle_area
                        .get((action_id - 100) as usize)
                        .is_some_and(|p| source_matches_target(p.top_card(), &game.card_data, card_id))
                } else {
                    false
                }
            }
            SelectionKind::EffectChoice => {
                pending.effect_choices.as_ref().is_some_and(|choices| {
                    choices.iter().any(|c| {
                        c.action_id == action_id
                            && c.source_card
                                .and_then(|h| game.card_data_for_handle(h))
                                .is_some_and(|d| card_matches_target(d, card_id))
                    })
                })
            }
            _ => false,
        };
        if matched {
            if let Some(fz) = preferred_zone {
                if action_matches_preferred_zone(&exp, action_id, fz) {
                    return Ok(action_id);
                }
                if first_any_match.is_none() {
                    first_any_match = Some(action_id);
                }
            } else {
                return Ok(action_id);
            }
        }
    }
    if let Some(fallback) = first_any_match {
        return Ok(fallback);
    }
    let sel_mask = build_action_mask(game, actor);
    Err(format!(
        "could not match card {card_id} in pending {:?} selection (prompt={}, valid=[{}], raw_valid={:?}, optional={}, sel_player={}, sel_pass={})",
        pending.kind,
        pending.prompt,
        sample_valid.join(", "),
        pending.valid_action_ids,
        pending.is_optional,
        actor,
        is_legal(&sel_mask, PASS)
    ))
}

fn drain_plan_queue(
    game: &mut Game,
    trace_rows: &[TraceRow],
    after_row_idx: usize,
    entities: &EntityMap,
    plan_queue: &mut VecDeque<PendingPlanStep>,
    rows: &mut Vec<Row>,
    step_counter: &mut u32,
    encoded_actions: &mut u32,
    expanded_plan_steps: &mut u32,
) {
    while let Some(next_step) = plan_queue.front().cloned() {
        let Some(pending) = &game.pending_selection else {
            plan_queue.clear();
            break;
        };
        let actor = pending.selecting_player;
        let mask = build_action_mask(game, actor);
        let phase_name = format!("{:?}", game.current_phase);

        let mut matched_material_idx: Option<usize> = None;
        let resolved = match &next_step {
            PendingPlanStep::OptionalAnswer(accept) => resolve_optional_prompt(game, &mask, *accept, None),
            PendingPlanStep::AcceptReplacement => {
                if matches!(pending.kind, SelectionKind::Replacement) {
                    resolve_optional_prompt(game, &mask, true, None)
                } else {
                    plan_queue.pop_front();
                    continue;
                }
            }
            PendingPlanStep::CompleteAcceptedReplacement(src_cid) => {
                let same_source = src_cid
                    .as_deref()
                    .is_none_or(|cid| pending_source_card_matches(game, pending, cid));
                // Only auto-complete a unique replacement payment when Aegis emitted NO
                // follow-up decision/attack row for `actor` (otherwise let that trace row
                // resolve the prompt directly so we never steal `eff-play-*`/`trash-src-*`!).
                let next_row_is_same_seat_decision = trace_rows
                    .get(after_row_idx..)
                    .unwrap_or(&[])
                    .iter()
                    .find_map(|tr| match tr {
                        TraceRow::Intent(TraceIntentRow {
                            intent: AegisIntent::Ready | AegisIntent::Other,
                            ..
                        })
                        | TraceRow::Reveal(_) => None,
                        TraceRow::Intent(ir) => Some(
                            ir.seat == actor
                                && matches!(
                                    ir.intent,
                                    AegisIntent::RespondDecision { .. } | AegisIntent::Attack { .. }
                                ),
                        ),
                        _ => Some(false),
                    })
                    .unwrap_or(false);
                if !same_source || next_row_is_same_seat_decision {
                    plan_queue.pop_front();
                    continue;
                }
                if matches!(pending.kind, SelectionKind::EffectChoice) {
                    let affirmatives: Vec<u16> = pending
                        .effect_choices
                        .as_ref()
                        .map(|cs| {
                            cs.iter()
                                .filter(|c| {
                                    let lbl = c.label.to_ascii_lowercase();
                                    c.action_id != PASS
                                        && is_legal(&mask, c.action_id)
                                        && !lbl.contains("don't")
                                        && !lbl.contains("decline")
                                        && !lbl.contains("do not")
                                })
                                .map(|c| c.action_id)
                                .collect()
                        })
                        .unwrap_or_default();
                    if affirmatives.len() == 1 {
                        Ok(affirmatives[0])
                    } else {
                        plan_queue.pop_front();
                        continue;
                    }
                } else if !matches!(
                    pending.kind,
                    SelectionKind::TriggerOrder | SelectionKind::Replacement
                ) {
                    let legal_non_pass: Vec<u16> = pending
                        .valid_action_ids
                        .iter()
                        .copied()
                        .filter(|&aid| aid != PASS && is_legal(&mask, aid))
                        .collect();
                    if legal_non_pass.len() == 1 {
                        Ok(legal_non_pass[0])
                    } else {
                        plan_queue.pop_front();
                        continue;
                    }
                } else {
                    plan_queue.pop_front();
                    continue;
                }
            }
            PendingPlanStep::TriggerKey {
                trigger_key,
                card_id_hint,
                ..
            } => {
                if game.current_phase == GamePhase::EffectChoice
                    && matches!(pending.kind, SelectionKind::TriggerOrder)
                {
                    // If the immediately following intent row for `actor` is a fresh
                    // `OrderTriggers` (e.g. a nested digivolve opened a new simultaneous
                    // trigger batch while outer `TriggerKey`s remained queued), yield so
                    // the fresh `OrderTriggers` row owns this `TriggerOrder`.
                    let next_intent = trace_rows
                        .get(after_row_idx.min(trace_rows.len())..)
                        .unwrap_or(&[])
                        .iter()
                        .find_map(|tr| match tr {
                            TraceRow::Intent(ir)
                                if !matches!(ir.intent, AegisIntent::Ready | AegisIntent::Other) =>
                            {
                                Some(ir)
                            }
                            _ => None,
                        });
                    let next_is_order_triggers = next_intent.is_some_and(|ir| {
                        ir.seat == actor
                            && matches!(
                                ir.intent,
                                AegisIntent::RespondDecision {
                                    response: AegisDecisionResponse::OrderTriggers { .. },
                                    ..
                                }
                            )
                    });
                    // If the remaining triggers are optional (PASS is legal) and the very next
                    // trace intent is already a top-level action, the player declined those
                    // remaining optional triggers — yield so `is_top_level_intent` PASSes them.
                    let next_is_top_level_on_optional = pending.is_optional
                        && is_legal(&mask, PASS)
                        && next_intent.is_some_and(|ir| {
                            matches!(
                                ir.intent,
                                AegisIntent::PlayCard { .. }
                                    | AegisIntent::Digivolve { .. }
                                    | AegisIntent::DnaDigivolve { .. }
                                    | AegisIntent::Attack { .. }
                                    | AegisIntent::HatchEgg
                                    | AegisIntent::MoveFromBreeding { .. }
                                    | AegisIntent::EndPhase { .. }
                                    | AegisIntent::Surrender
                            )
                        });
                    if next_is_order_triggers || next_is_top_level_on_optional {
                        break;
                    }
                    let preferred_ordinal = card_id_hint.as_deref().and_then(|cid| {
                        upcoming_trigger_ordinal_for_card(trace_rows, &[], after_row_idx, actor, cid)
                    });
                    let preferred_keyword = card_id_hint.as_deref().and_then(|cid| {
                        upcoming_trigger_keyword_for_card(trace_rows, &[], after_row_idx, actor, cid)
                    });
                    match_trigger_choice(
                        game,
                        &mask,
                        trigger_key,
                        card_id_hint.as_deref(),
                        true,
                        preferred_ordinal,
                        preferred_keyword.as_deref(),
                    )
                } else {
                    break;
                }
            }
            PendingPlanStep::TargetCardId(cid) => match_selection_card(game, &mask, cid),
            PendingPlanStep::TargetCardInZone { card_id, from_zone } => {
                match_selection_card_in_zone(game, &mask, card_id, from_zone.as_deref())
            }
            PendingPlanStep::MaterialSet(mats) => {
                if !matches!(
                    pending.kind,
                    SelectionKind::Material
                        | SelectionKind::CountCappedMultiSelect { .. }
                        | SelectionKind::DpBudget { .. }
                        | SelectionKind::PlayCostBudget { .. }
                        | SelectionKind::UnionZone { .. }
                        | SelectionKind::Trash
                        | SelectionKind::Hand
                ) {
                    plan_queue.pop_front();
                    continue;
                }
                if let Some((idx, action_id)) = mats
                    .iter()
                    .enumerate()
                    .find_map(|(i, cid)| match_selection_card(game, &mask, cid).ok().map(|a| (i, a)))
                {
                    matched_material_idx = Some(idx);
                    Ok(action_id)
                } else {
                    Err(format!("no material in {mats:?} matched pending {:?}", pending.kind))
                }
            }
            PendingPlanStep::TrashedSourceCardId {
                card_id: cid,
                preferred_action,
            } => {
                if matches!(pending.kind, SelectionKind::EffectChoice) {
                    if let Some(action_id) =
                        match_effect_choice_by_card_ids(game, pending, &mask, &[cid.as_str()])
                    {
                        Ok(action_id)
                    } else {
                        plan_queue.pop_front();
                        continue;
                    }
                } else if matches!(pending.kind, SelectionKind::OwnField) {
                    let pl = pending.prompt.to_ascii_lowercase();
                    let is_trash_under = pl.contains("trash")
                        && (pl.contains("under")
                            || pl.contains("face-down")
                            || pl.contains("source")
                            || pl.contains("digivolution"));
                    let target_player = pending.zone_owner.unwrap_or(actor);
                    let ba = &game.player(target_player).battle_area;
                    let perm_has_bottom = |aid: u16| {
                        (100..114).contains(&aid)
                            && is_legal(&mask, aid)
                            && ba.get((aid - 100) as usize).is_some_and(|p| {
                                p.card_sources.len() > 1
                                    && source_matches_target(
                                        &p.card_sources[0],
                                        &game.card_data,
                                        cid,
                                    )
                            })
                    };
                    let perm_has_any_src = |aid: u16| {
                        (100..114).contains(&aid)
                            && is_legal(&mask, aid)
                            && ba.get((aid - 100) as usize).is_some_and(|p| {
                                p.card_sources.len() > 1
                                    && p.card_sources[..p.card_sources.len() - 1]
                                        .iter()
                                        .any(|c| source_matches_target(c, &game.card_data, cid))
                            })
                    };
                    let matched = is_trash_under
                        .then(|| {
                            preferred_action
                                .filter(|aid| {
                                    pending.valid_action_ids.contains(aid)
                                        && (perm_has_bottom(*aid) || perm_has_any_src(*aid))
                                })
                                .or_else(|| {
                                    pending
                                        .valid_action_ids
                                        .iter()
                                        .copied()
                                        .find(|&aid| perm_has_bottom(aid))
                                })
                                .or_else(|| {
                                    pending
                                        .valid_action_ids
                                        .iter()
                                        .copied()
                                        .find(|&aid| perm_has_any_src(aid))
                                })
                        })
                        .flatten();
                    if let Some(action_id) = matched {
                        Ok(action_id)
                    } else {
                        plan_queue.pop_front();
                        continue;
                    }
                } else {
                    plan_queue.pop_front();
                    continue;
                }
            }
            PendingPlanStep::DeDigivolveCount(want) => {
                if matches!(pending.kind, SelectionKind::EffectChoice)
                    && pending
                        .effect_choices
                        .as_ref()
                        .is_some_and(|cs| cs.iter().any(|c| count_choice_declared(c).is_some()))
                {
                    if let Some(action_id) = pending.effect_choices.as_ref().and_then(|cs| {
                        cs.iter()
                            .find(|c| {
                                c.action_id != PASS
                                    && is_legal(&mask, c.action_id)
                                    && count_choice_declared(c) == Some(u64::from(*want))
                            })
                            .or_else(|| {
                                cs.iter()
                                    .filter(|c| {
                                        c.action_id != PASS
                                            && is_legal(&mask, c.action_id)
                                            && count_choice_declared(c).is_some()
                                    })
                                    .max_by_key(|c| count_choice_declared(c).unwrap_or(0))
                            })
                            .map(|c| c.action_id)
                    }) {
                        Ok(action_id)
                    } else {
                        plan_queue.pop_front();
                        continue;
                    }
                } else if matches!(pending.kind, SelectionKind::CountCappedMultiSelect { .. }) {
                    // Still picking remaining targets of a multi-target `<De-Digivolve N>`;
                    // keep queued `DeDigivolveCount`s until the count prompt opens.
                    break;
                } else {
                    plan_queue.pop_front();
                    continue;
                }
            }
            PendingPlanStep::AttackAction(action_id) => {
                if is_legal(&mask, *action_id) {
                    Ok(*action_id)
                } else {
                    Err(format!("queued attack action {action_id} not legal"))
                }
            }
            PendingPlanStep::DeclineIfOptional => {
                // Never let a leftover `DeclineIfOptional` from a completed prior selection
                // decline a FRESH multi-pick (`picked == 0`) or a fresh `SelectMaterial`
                // play/source prompt; a trailing `PASS` only closes an in-progress multi-pick.
                let is_fresh_multipick = matches!(
                    pending.kind,
                    SelectionKind::CountCappedMultiSelect { picked: 0, .. }
                        | SelectionKind::DpBudget { picked: 0, .. }
                        | SelectionKind::PlayCostBudget { picked: 0, .. }
                        | SelectionKind::SourceMulti { picked: 0, .. }
                );
                if is_fresh_multipick {
                    plan_queue.pop_front();
                    continue;
                }
                let lookahead_matches = trace_rows
                    .get(after_row_idx..after_row_idx.saturating_add(4).min(trace_rows.len()))
                    .unwrap_or(&[])
                    .iter()
                    .any(|tr| match tr {
                        TraceRow::Intent(next_row)
                            if !matches!(next_row.intent, AegisIntent::Ready | AegisIntent::Other)
                                && next_row.seat == actor =>
                        {
                            let mut probe_entities = entities.clone();
                            probe_entities.absorb(next_row);
                            (matches!(next_row.intent, AegisIntent::Attack { .. })
                                && pending.prompt.to_ascii_lowercase().contains("attack"))
                                || resolve_intent_action(
                                    game,
                                    &mask,
                                    actor,
                                    next_row,
                                    &probe_entities,
                                    &mut VecDeque::new(),
                                )
                                .is_ok()
                        }
                        _ => false,
                    });
                if lookahead_matches {
                    plan_queue.pop_front();
                    break;
                }
                if pending.is_optional && is_legal(&mask, PASS) {
                    Ok(PASS)
                } else {
                    plan_queue.pop_front();
                    continue;
                }
            }
        };

        let Ok(action_id) = resolved else {
            break;
        };

        if let Some(mat_idx) = matched_material_idx {
            if let Some(PendingPlanStep::MaterialSet(mats)) = plan_queue.front_mut() {
                mats.remove(mat_idx);
                if mats.is_empty() {
                    plan_queue.pop_front();
                }
            }
        } else {
            let popped = plan_queue.pop_front();
            if let Some(PendingPlanStep::TriggerKey {
                optional_preset: Some(preset),
                ..
            }) = popped
            {
                plan_queue.push_front(PendingPlanStep::OptionalAnswer(preset));
            }
        }

        let mem = Some(p0_memory(game));
        emit_resolved_step(
            game,
            rows,
            step_counter,
            encoded_actions,
            actor,
            action_id,
            phase_name,
            "aegis_converter_plan",
            false,
            mem,
            None,
        );
        *expanded_plan_steps += 1;
        let _ = game.decode_action(action_id, actor);
        let plan_paid_cost = trace_rows
            .get(after_row_idx.saturating_sub(1))
            .and_then(|r| match r {
                TraceRow::Intent(ir) => ir.paid_cost,
                _ => None,
            });
        auto_resolve_digivolve_cost_choice(
            game,
            trace_rows,
            after_row_idx,
            actor,
            mem,
            plan_paid_cost,
            None,
            rows,
            step_counter,
            encoded_actions,
            expanded_plan_steps,
        );
        skip_forced_single_ordering_prompts(game);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trace::{parse_trace, TraceEnd, TraceStart, TRACE_FORMAT};
    use digimon_engine::card_data::CardData;
    use digimon_engine::dcgo_recording::parse_jsonl;

    fn synthetic_db() -> HashMap<String, CardData> {
        let json = r#"{
            "BT1-001": {
                "card_id": "BT1-001", "card_name_eng": "Yokomon",
                "card_effect_class_name": "BT1_001", "play_cost": 0, "dp": -1,
                "level": 2, "card_kind": 3, "rarity": 0, "card_colors": [0],
                "type_eng": ["Bulb"], "form_eng": ["In-Training"], "attribute_eng": [],
                "effect_description_eng": "", "inherited_effect_description_eng": "",
                "security_effect_description_eng": "", "evo_costs": []
            },
            "BT1-010": {
                "card_id": "BT1-010", "card_name_eng": "Agumon",
                "card_effect_class_name": "BT1_010", "play_cost": 3, "dp": 2000,
                "level": 3, "card_kind": 0, "rarity": 0, "card_colors": [0],
                "type_eng": ["Reptile"], "form_eng": ["Rookie"], "attribute_eng": ["Vaccine"],
                "effect_description_eng": "", "inherited_effect_description_eng": "",
                "security_effect_description_eng": "", "evo_costs": []
            },
            "SYNTH-010": {
                "card_id": "SYNTH-010", "card_name_eng": "VanillaMon",
                "card_effect_class_name": "SYNTH_010", "play_cost": 3, "dp": 2000,
                "level": 3, "card_kind": 0, "rarity": 0, "card_colors": [0],
                "type_eng": ["Reptile"], "form_eng": ["Rookie"], "attribute_eng": ["Vaccine"],
                "effect_description_eng": "", "inherited_effect_description_eng": "",
                "security_effect_description_eng": "", "evo_costs": []
            }
        }"#;
        CardData::load_from_str(json).unwrap()
    }

    #[test]
    fn converts_opening_mulligan_hatch_play_and_pass_to_valid_recording_v1() {
        let db = synthetic_db();
        let deck: Vec<String> = (0..50).map(|_| "BT1-010".to_string()).collect();
        let eggs: Vec<String> = (0..4).map(|_| "BT1-001".to_string()).collect();

        let trace = NormalizedTrace {
            start: TraceStart {
                format: TRACE_FORMAT.to_string(),
                match_id: "test-match-1".to_string(),
                timestamp: "2026-11-26T00:00:00Z".to_string(),
                first_player: 0,
                is_ai: true,
                p0_deck_post_shuffle: deck.clone(),
                p1_deck_post_shuffle: Some(deck),
                p1_decklist_composition: None,
                p0_egg_deck: Some(eggs.clone()),
                p1_egg_deck: Some(eggs),
                is_partial: false,
            },
            rows: vec![
                TraceRow::Intent(TraceIntentRow {
                    seq: 0,
                    seat: 0,
                    memory_before: None,
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::Mulligan { keep: true },
                }),
                TraceRow::Intent(TraceIntentRow {
                    seq: 1,
                    seat: 1,
                    memory_before: None,
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::Mulligan { keep: true },
                }),
                TraceRow::Intent(TraceIntentRow {
                    seq: 2,
                    seat: 0,
                    memory_before: Some(0),
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::HatchEgg,
                }),
                TraceRow::Intent(TraceIntentRow {
                    seq: 3,
                    seat: 0,
                    memory_before: Some(0),
                    resolved_card_id: Some("BT1-010".to_string()),
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::PlayCard {
                        instance_id: "inst-1".to_string(),
                        use_as: None,
                        digi_xros: None,
                        assembly: None,
                    },
                }),
            ],
            end: Some(TraceEnd {
                winner: Some(0),
                total_turns: 1,
                reason: "test".to_string(),
            }),
        };

        let result = convert_trace(&trace, &db).expect("conversion should succeed");
        assert_eq!(result.encoder_failures, 0, "rows={:?}", result.rows);
        assert_eq!(result.encoded_actions, 4);

        // Round-trip through canonical RecordingV1 parser (dcgo-replay contract)
        let jsonl: String = result
            .rows
            .iter()
            .map(|r| serde_json::to_string(r).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        let parsed = parse_jsonl(&jsonl).expect("valid RecordingV1 JSONL");
        assert_eq!(parsed.start.game_id, "aegis:test-match-1");
        assert_eq!(parsed.rows.len(), 4);
    }

    #[test]
    fn parses_jsonl_trace_round_trip() {
        let header = TraceRow::MatchStart(TraceStart {
            format: TRACE_FORMAT.to_string(),
            match_id: "rt-1".to_string(),
            timestamp: "2026-11-26T00:00:00Z".to_string(),
            first_player: 0,
            is_ai: true,
            p0_deck_post_shuffle: vec!["BT1-010".to_string()],
            p1_deck_post_shuffle: Some(vec!["BT1-010".to_string()]),
            p1_decklist_composition: None,
            p0_egg_deck: None,
            p1_egg_deck: None,
            is_partial: false,
        });
        let raw = format!("{}\n", serde_json::to_string(&header).unwrap());
        let parsed = parse_trace(raw.as_bytes()).expect("parses cleanly");
        assert_eq!(parsed.start.match_id, "rt-1");
    }

    #[test]
    fn skips_redundant_optional_and_encodes_surrender_to_concede() {
        let db = synthetic_db();
        let deck: Vec<String> = (0..50).map(|_| "BT1-010".to_string()).collect();
        let eggs: Vec<String> = (0..4).map(|_| "BT1-001".to_string()).collect();

        let trace = NormalizedTrace {
            start: TraceStart {
                format: TRACE_FORMAT.to_string(),
                match_id: "test-surrender".to_string(),
                timestamp: "2026-11-26T00:00:00Z".to_string(),
                first_player: 0,
                is_ai: false,
                p0_deck_post_shuffle: deck.clone(),
                p1_deck_post_shuffle: Some(deck),
                p1_decklist_composition: None,
                p0_egg_deck: Some(eggs.clone()),
                p1_egg_deck: Some(eggs),
                is_partial: true,
            },
            rows: vec![
                TraceRow::Intent(TraceIntentRow {
                    seq: 0,
                    seat: 0,
                    memory_before: None,
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::Mulligan { keep: true },
                }),
                TraceRow::Intent(TraceIntentRow {
                    seq: 1,
                    seat: 1,
                    memory_before: None,
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::Mulligan { keep: true },
                }),
                // Hatch auto-enters Main; a redundant Breeding pass is skipped harmlessly.
                TraceRow::Intent(TraceIntentRow {
                    seq: 2,
                    seat: 0,
                    memory_before: Some(0),
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::HatchEgg,
                }),
                TraceRow::Intent(TraceIntentRow {
                    seq: 3,
                    seat: 0,
                    memory_before: Some(0),
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::EndPhase {
                        phase: Some("Breeding".to_string()),
                    },
                }),
                // Redundant optional accept hint with no pending prompt is skipped.
                TraceRow::Intent(TraceIntentRow {
                    seq: 4,
                    seat: 0,
                    memory_before: None,
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::RespondDecision {
                        decision_id: "hint-1".to_string(),
                        response: AegisDecisionResponse::Optional { accept: true },
                    },
                }),
                TraceRow::Intent(TraceIntentRow {
                    seq: 5,
                    seat: 1,
                    memory_before: Some(0),
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::Surrender,
                }),
            ],
            end: Some(TraceEnd {
                winner: Some(0),
                total_turns: 1,
                reason: "surrender".to_string(),
            }),
        };

        let result = convert_trace(&trace, &db).expect("conversion should succeed");
        assert_eq!(result.encoder_failures, 0, "rows={:?}", result.rows);
        // 2 mulligans + 1 hatch + 1 surrender = 4 actions (Breeding PASS + redundant optional skipped)
        assert_eq!(result.encoded_actions, 4);
        assert!(matches!(
            result.rows.last(),
            Some(Row::GameEnd(ge)) if ge.winner == 0 && ge.reason == "surrender"
        ));
    }

    fn setup_main_phase_game() -> (HashMap<String, CardData>, Game) {
        let db = synthetic_db();
        let deck: Vec<String> = (0..50).map(|_| "SYNTH-010".to_string()).collect();
        let eggs: Vec<String> = (0..4).map(|_| "BT1-001".to_string()).collect();
        let mut p0 = deck.clone();
        p0.extend(eggs.clone());
        let mut p1 = deck;
        p1.extend(eggs);
        let mut game =
            Game::new_with_ordered_decks(&[p0, p1], &db, Rules::standard(), Some(0), 0).unwrap();
        // Keep mulligans and hatch so seat 0 is in Main phase.
        game.decode_action(0, 0);
        game.decode_action(0, 1);
        game.decode_action(HATCH, 0);
        (db, game)
    }

    #[test]
    fn match_selection_card_refuses_trigger_order() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let handle = game.player(0).hand[0].card_index;
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::TriggerOrder,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30],
            is_optional: true,
            prompt: "Choose which triggered effect to resolve next (1 pending)".to_string(),
            effect_choices: Some(vec![EffectChoiceEntry {
                label: "BT1-010".to_string(),
                action_id: 30,
                source_card: Some(CardHandle(handle)),
                source_kind: Some(EffectSourceKind::Digimon),
                timing: None,
                is_optional: true,
                keyword: None,
                count_choice: None,
                observation_metadata: Default::default(),
            }]),
            source_card: CardHandle(handle),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let err = match_selection_card(&game, &mask, "SYNTH-010").unwrap_err();
        assert!(err.contains("TriggerOrder"), "unexpected error: {err}");
    }

    #[test]
    fn resolve_optional_rejects_mismatched_replacement_source_card() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let synth_idx = game.player(0).hand[0].card_index;
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::Replacement,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![59],
            is_optional: true,
            prompt: "You may activate SYNTH-010's triggered effect".to_string(),
            effect_choices: None,
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: Some(Box::new(|_| {})),
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        // Mismatched card hint must NOT accept SYNTH-010's Replacement prompt.
        assert!(resolve_optional_prompt(&game, &mask, true, Some("BT4-104")).is_err());
        // Matching card hint accepts cleanly.
        assert_eq!(
            resolve_optional_prompt(&game, &mask, true, Some("SYNTH-010")).unwrap(),
            59
        );
    }

    #[test]
    fn pick_effect_choice_honors_from_zone_hint() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let agumon_idx = game.player(0).hand[0].card_index;
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31, 32],
            is_optional: false,
            prompt: "Play a card from hand or this Digimon's digivolution cards?".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    label: "Hand".to_string(),
                    action_id: 30,
                    source_card: Some(CardHandle(agumon_idx)),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                count_choice: None,
                observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "Sources".to_string(),
                    action_id: 31,
                    source_card: Some(CardHandle(agumon_idx)),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                count_choice: None,
                observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "Don't play".to_string(),
                    action_id: 32,
                    source_card: Some(CardHandle(agumon_idx)),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                count_choice: None,
                observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(agumon_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let entities = EntityMap::default();
        let intent_row = TraceIntentRow {
            seq: 1,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("BT1-010".to_string()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: Some("digivolutionCards".to_string()),
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "eff-play-1".to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec!["inst-1".to_string()],
                },
            },
        };
        let picked = pick_effect_choice_for_intent(
            &game,
            game.pending_selection.as_ref().unwrap(),
            &mask,
            &intent_row,
            &entities,
            &[],
            &[],
            0,
        );
        assert_eq!(picked, Some(31));
    }

    #[test]
    fn upcoming_row_accepts_replacement_recognizes_matching_optional_accept() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let synth_idx = game.player(0).hand[0].card_index;
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::Replacement,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![59],
            is_optional: true,
            prompt: "You may activate SYNTH-010's triggered effect".to_string(),
            effect_choices: None,
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: Some(Box::new(|_| {})),
            card_choice: None,
            zone_owner: None,
        });
        let pending = game.pending_selection.as_ref().unwrap();
        let entities = EntityMap::default();
        let matching_rows = vec![TraceRow::Intent(TraceIntentRow {
            seq: 1,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("SYNTH-010".to_string()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "SYNTH-010/ir-1-0".to_string(),
                response: AegisDecisionResponse::Optional { accept: true },
            },
        })];
        assert!(upcoming_row_accepts_replacement(
            &game,
            pending,
            &matching_rows,
            &[false],
            0,
            &entities,
            4,
        ));
        let non_matching_rows = vec![TraceRow::Intent(TraceIntentRow {
            seq: 1,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("BT4-104".to_string()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "BT4-104/ir-25-0".to_string(),
                response: AegisDecisionResponse::Optional { accept: true },
            },
        })];
        assert!(!upcoming_row_accepts_replacement(
            &game,
            pending,
            &non_matching_rows,
            &[false],
            0,
            &entities,
            4,
        ));
    }

    #[test]
    fn pick_effect_choice_matches_place_hand_decision_id_and_lookahead_from_zone() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let synth_idx = game.player(0).hand[0].card_index;
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31, 32],
            is_optional: false,
            prompt: "Choose cost to pay".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    label: "Trash 1 card in your hand".to_string(),
                    action_id: 30,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "Place 1 card in your hand face down under a Tamer".to_string(),
                    action_id: 31,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "Don't pay the cost".to_string(),
                    action_id: 32,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let entities = EntityMap::default();
        let place_row = TraceIntentRow {
            seq: 1,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("SYNTH-010".to_string()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "place-hand-1".to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec!["SYNTH-010".to_string()],
                },
            },
        };
        assert_eq!(
            pick_effect_choice_for_intent(
                &game,
                game.pending_selection.as_ref().unwrap(),
                &mask,
                &place_row,
                &entities,
                &[],
                &[],
                0,
            ),
            Some(31)
        );
    }

    #[test]
    fn entity_map_disambiguates_duplicate_top_card_permanents() {
        let (_db, mut game) = setup_main_phase_game();
        // Play two identical BT1-010 Digimon onto seat 0's battle area (slots 0 and 1).
        game.memory = 10;
        game.decode_action(PLAY_HAND_START, 0);
        game.decode_action(PLAY_HAND_START, 0);
        assert_eq!(
            game.player(0).battle_area.len(),
            2,
            "phase={:?} mem={} tp={} hand={}",
            game.current_phase,
            game.memory,
            game.turn_player(),
            game.player(0).hand.len()
        );

        let mut entities = EntityMap::default();
        // Bind perm-b to slot 1; perm-a is unbound.
        entities.bind_permanent("perm-b", 0, &game.player(0).battle_area[1]);

        assert_eq!(
            find_field_slot_for_perm(&game, &entities, 0, "perm-b", "SYNTH-010"),
            Some(1)
        );
        // Unbound perm-a skips slot 1 (bound to perm-b) and resolves to slot 0.
        assert_eq!(
            find_field_slot_for_perm(&game, &entities, 0, "perm-a", "SYNTH-010"),
            Some(0)
        );
    }

    #[test]
    fn stale_end_phase_does_not_pass_new_turn_players_trigger() {
        let db = synthetic_db();
        let deck: Vec<String> = (0..50).map(|_| "SYNTH-010".to_string()).collect();
        let eggs: Vec<String> = (0..4).map(|_| "BT1-001".to_string()).collect();

        // Seat 0 plays BT1-010 (cost 3, memory 0 -> -3, auto-rotates to Seat 1 Breeding).
        // Seat 0's stale EndPhase("End") arrives after turn already rotated; must be skipped
        // cleanly without emitting a spurious action or failure.
        let trace = NormalizedTrace {
            start: TraceStart {
                format: TRACE_FORMAT.to_string(),
                match_id: "test-stale-end".to_string(),
                timestamp: "2026-11-27T00:00:00Z".to_string(),
                first_player: 0,
                is_ai: false,
                p0_deck_post_shuffle: deck.clone(),
                p1_deck_post_shuffle: Some(deck),
                p1_decklist_composition: None,
                p0_egg_deck: Some(eggs.clone()),
                p1_egg_deck: Some(eggs),
                is_partial: true,
            },
            rows: vec![
                TraceRow::Intent(TraceIntentRow {
                    seq: 0,
                    seat: 0,
                    memory_before: None,
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::Mulligan { keep: true },
                }),
                TraceRow::Intent(TraceIntentRow {
                    seq: 1,
                    seat: 1,
                    memory_before: None,
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::Mulligan { keep: true },
                }),
                TraceRow::Intent(TraceIntentRow {
                    seq: 2,
                    seat: 0,
                    memory_before: Some(0),
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::HatchEgg,
                }),
                TraceRow::Intent(TraceIntentRow {
                    seq: 3,
                    seat: 0,
                    memory_before: Some(0),
                    resolved_card_id: Some("SYNTH-010".to_string()),
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::PlayCard {
                        instance_id: "inst-1".to_string(),
                        use_as: None,
                        digi_xros: None,
                        assembly: None,
                    },
                }),
                // Stale EndPhase from seat 0 after turn already rotated to seat 1.
                TraceRow::Intent(TraceIntentRow {
                    seq: 4,
                    seat: 0,
                    memory_before: Some(-3),
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::EndPhase {
                        phase: Some("End".to_string()),
                    },
                }),
                TraceRow::Intent(TraceIntentRow {
                    seq: 5,
                    seat: 1,
                    memory_before: Some(-3),
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::HatchEgg,
                }),
            ],
            end: Some(TraceEnd {
                winner: None,
                total_turns: 2,
                reason: "test".to_string(),
            }),
        };

        let result = convert_trace(&trace, &db).expect("conversion should succeed");
        assert_eq!(result.encoder_failures, 0, "rows={:?}", result.rows);
        // 2 mulligans + hatch + play + seat 1 hatch = 5 (stale EndPhase skipped).
        assert_eq!(result.encoded_actions, 5);
    }

    #[test]
    fn optional_accept_rejects_non_choice_and_mismatched_card_hint() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let synth_idx = game.player(0).hand[0].card_index;

        // 1. Non-choice selection (OrderedPermutation) must be rejected by resolve_optional_prompt.
        game.current_phase = GamePhase::SelectReveal;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::OrderedPermutation { remaining: 2 },
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "Choose the next card to place at the bottom of the deck".to_string(),
            effect_choices: None,
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        assert!(resolve_optional_prompt(&game, &mask, true, None).is_err());

        // 2. TriggerOrder with mismatched card_id_hint must be rejected (no fallback to valid_action_ids[0]).
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::TriggerOrder,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30],
            is_optional: true,
            prompt: "Choose which triggered effect to resolve next (1 pending)".to_string(),
            effect_choices: Some(vec![EffectChoiceEntry {
                label: "VanillaMon effect".to_string(),
                action_id: 30,
                source_card: Some(CardHandle(synth_idx)),
                source_kind: None,
                timing: None,
                keyword: None,
                is_optional: true,
                count_choice: None,
                observation_metadata: Default::default(),
            }]),
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        assert!(resolve_optional_prompt(&game, &mask, true, Some("BT1-010")).is_err());
        assert_eq!(
            resolve_optional_prompt(&game, &mask, true, Some("SYNTH-010")),
            Ok(30)
        );
    }

    #[test]
    fn respond_barrier_on_trigger_order_selects_barrier_and_queues_replacement() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let synth_idx = game.player(0).hand[0].card_index;
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::TriggerOrder,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: true,
            prompt: "Choose which triggered effect to resolve next (2 pending)".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    label: "[All Turns] leave field".to_string(),
                    action_id: 30,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: true,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "<Barrier>".to_string(),
                    action_id: 31,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: true,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let entities = EntityMap::default();
        let mut plan_queue = VecDeque::new();
        let row = TraceIntentRow {
            seq: 1,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("BT1-010".to_string()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondBarrier {
                accept: true,
                permanent_id: "perm-1".to_string(),
            },
        };
        let action = resolve_intent_action(&game, &mask, 0, &row, &entities, &mut plan_queue)
            .expect("respondBarrier should match <Barrier> in TriggerOrder");
        assert_eq!(action, 31);
        assert!(matches!(
            plan_queue.front(),
            Some(PendingPlanStep::AcceptReplacement)
        ));
    }

    #[test]
    fn order_cards_rejects_reveal_and_requires_ordered_permutation() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let synth_idx = game.player(0).hand[0].card_index;
        game.current_phase = GamePhase::SelectReveal;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::Reveal,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30],
            is_optional: true,
            prompt: "Choose a revealed card".to_string(),
            effect_choices: None,
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let entities = EntityMap::default();
        let mut plan_queue = VecDeque::new();
        let resp = AegisDecisionResponse::OrderCards {
            order: vec!["SYNTH-010".to_string()],
            direction: Some("bottom".to_string()),
        };
        assert!(resolve_decision_response(
            &game,
            &mask,
            &resp,
            None,
            None,
            None,
            &entities,
            &mut plan_queue,
        )
        .is_err());
    }

    #[test]
    fn synthetic_off_field_tgt_is_skipped_when_no_pending_selection() {
        let db = synthetic_db();
        let deck: Vec<String> = (0..50).map(|_| "SYNTH-010".to_string()).collect();
        let eggs: Vec<String> = (0..4).map(|_| "BT1-001".to_string()).collect();
        let mut resolved_ids = HashMap::new();
        resolved_ids.insert("perm-ghost".to_string(), "BT1-010".to_string());

        let trace = NormalizedTrace {
            start: TraceStart {
                format: TRACE_FORMAT.to_string(),
                match_id: "test-off-field-tgt".to_string(),
                timestamp: "2026-11-27T00:00:00Z".to_string(),
                first_player: 0,
                is_ai: false,
                p0_deck_post_shuffle: deck.clone(),
                p1_deck_post_shuffle: Some(deck),
                p1_decklist_composition: None,
                p0_egg_deck: Some(eggs.clone()),
                p1_egg_deck: Some(eggs),
                is_partial: true,
            },
            rows: vec![
                TraceRow::Intent(TraceIntentRow {
                    seq: 0,
                    seat: 0,
                    memory_before: None,
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::Mulligan { keep: true },
                }),
                TraceRow::Intent(TraceIntentRow {
                    seq: 1,
                    seat: 1,
                    memory_before: None,
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::Mulligan { keep: true },
                }),
                TraceRow::Intent(TraceIntentRow {
                    seq: 2,
                    seat: 0,
                    memory_before: Some(0),
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids: HashMap::new(),
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::HatchEgg,
                }),
                // Reconstructed tgt-* referencing BT1-010 (not on either field) with no pending selection.
                TraceRow::Intent(TraceIntentRow {
                    seq: 3,
                    seat: 0,
                    memory_before: Some(0),
                    resolved_card_id: None,
                    resolved_target_card_id: None,
                    resolved_ids,
                    from_zone: None,
                    trashed_card_ids: None,
                    paid_cost: None,
                    trashed_security_seat: None,
                    de_digivolve_count: None,
                    intent: AegisIntent::RespondDecision {
                        decision_id: "tgt-52".to_string(),
                        response: AegisDecisionResponse::ChooseTargets {
                            instance_ids: vec!["perm-ghost".to_string()],
                        },
                    },
                }),
            ],
            end: Some(TraceEnd {
                winner: None,
                total_turns: 1,
                reason: "test".to_string(),
            }),
        };

        let result = convert_trace(&trace, &db).expect("conversion should succeed");
        assert_eq!(result.encoder_failures, 0, "rows={:?}", result.rows);
        assert_eq!(result.encoded_actions, 3);
    }

    #[test]
    fn respond_barrier_matches_fullwidth_inherited_text_on_effect_choice() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let json = r#"{
            "BT1-001": {
                "card_id": "BT1-001", "card_name_eng": "Yokomon",
                "card_effect_class_name": "BT1_001", "play_cost": 0, "dp": -1,
                "level": 2, "card_kind": 3, "rarity": 0, "card_colors": [0],
                "type_eng": ["Bulb"], "form_eng": ["In-Training"], "attribute_eng": [],
                "effect_description_eng": "", "inherited_effect_description_eng": "",
                "security_effect_description_eng": "", "evo_costs": []
            },
            "SYNTH-010": {
                "card_id": "SYNTH-010", "card_name_eng": "OtherMon",
                "card_effect_class_name": "SYNTH_010", "play_cost": 3, "dp": 2000,
                "level": 3, "card_kind": 0, "rarity": 0, "card_colors": [0],
                "type_eng": ["Reptile"], "form_eng": ["Rookie"], "attribute_eng": ["Vaccine"],
                "effect_description_eng": "[All Turns] Leave replacement", "inherited_effect_description_eng": "",
                "security_effect_description_eng": "", "evo_costs": []
            },
            "SYNTH-BAR": {
                "card_id": "SYNTH-BAR", "card_name_eng": "BarrierMon",
                "card_effect_class_name": "SYNTH_BAR", "play_cost": 3, "dp": 2000,
                "level": 3, "card_kind": 0, "rarity": 0, "card_colors": [0],
                "type_eng": ["Reptile"], "form_eng": ["Rookie"], "attribute_eng": ["Vaccine"],
                "effect_description_eng": "", "inherited_effect_description_eng": "＜Barrier＞ (When this Digimon would be deleted in battle...)",
                "security_effect_description_eng": "", "evo_costs": []
            }
        }"#;
        let db = CardData::load_from_str(json).unwrap();
        let mut deck: Vec<String> = (0..25).map(|_| "SYNTH-010".to_string()).collect();
        deck.extend((0..25).map(|_| "SYNTH-BAR".to_string()));
        deck.extend((0..4).map(|_| "BT1-001".to_string()));
        let mut game = Game::new_with_ordered_decks(
            &[deck.clone(), deck],
            &db,
            Rules::standard(),
            Some(1),
            0,
        )
        .unwrap();
        game.decode_action(0, 0);
        game.decode_action(0, 1);
        game.decode_action(HATCH, 0);
        let other_idx = game
            .player(0)
            .hand
            .iter()
            .chain(game.player(0).deck.iter())
            .find(|c| c.card_id(&game.card_data) == "SYNTH-010")
            .unwrap()
            .card_index;
        let bar_idx = game
            .player(0)
            .hand
            .iter()
            .chain(game.player(0).deck.iter())
            .find(|c| c.card_id(&game.card_data) == "SYNTH-BAR")
            .unwrap()
            .card_index;

        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: true,
            prompt: "Choose replacement effect".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    label: "SYNTH-010 WhenWouldBeDeleted".to_string(),
                    action_id: 30,
                    source_card: Some(CardHandle(other_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: true,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "SYNTH-BAR WhenWouldBeDeleted".to_string(),
                    action_id: 31,
                    source_card: Some(CardHandle(bar_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: true,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(other_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let entities = EntityMap::default();
        let mut plan_queue = VecDeque::new();
        let row = TraceIntentRow {
            seq: 1,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("SYNTH-010".to_string()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondBarrier {
                accept: true,
                permanent_id: "perm-1".to_string(),
            },
        };
        let action = resolve_intent_action(&game, &mask, 0, &row, &entities, &mut plan_queue)
            .expect("respondBarrier should match full-width ＜Barrier＞ on EffectChoice");
        assert_eq!(action, 31);
        assert!(matches!(
            plan_queue.front(),
            Some(PendingPlanStep::AcceptReplacement)
        ));
    }

    #[test]
    fn push_plan_front_orders_inner_steps_before_outer_triggers() {
        let mut plan_queue = VecDeque::new();
        plan_queue.push_back(PendingPlanStep::TriggerKey {
            trigger_key: "OUTER-1".to_string(),
            card_id_hint: Some("OUTER-1".to_string()),
            optional_preset: None,
        });
        push_plan_front(
            &mut plan_queue,
            vec![
                PendingPlanStep::TargetCardId("INNER-A".to_string()),
                PendingPlanStep::TargetCardId("INNER-B".to_string()),
            ],
        );
        let labels: Vec<String> = plan_queue
            .iter()
            .map(|s| match s {
                PendingPlanStep::TargetCardId(c) => c.clone(),
                PendingPlanStep::TriggerKey { trigger_key, .. } => trigger_key.clone(),
                _ => "other".to_string(),
            })
            .collect();
        assert_eq!(labels, vec!["INNER-A", "INNER-B", "OUTER-1"]);
    }

    #[test]
    fn pick_effect_choice_prefers_modal_decision_id_over_shared_zone_label() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let synth_idx = game.player(0).hand[0].card_index;
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31, 32],
            is_optional: false,
            prompt: "Choose cost to pay".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    label: "Trash 1 card in your hand".to_string(),
                    action_id: 30,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "Place 1 card in your hand face down under a Tamer".to_string(),
                    action_id: 31,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "Don't pay".to_string(),
                    action_id: 32,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let entities = EntityMap::default();
        // Both choices contain "hand", and `place-hand-68` carries `from_zone: Some("hand")`.
        // Modal `place-hand-*` decisionId must beat generic `from_zone: "hand"` and pick 31.
        let place_row = TraceIntentRow {
            seq: 1,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("SYNTH-010".to_string()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: Some("hand".to_string()),
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "place-hand-68".to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec!["SYNTH-010".to_string()],
                },
            },
        };
        assert_eq!(
            pick_effect_choice_for_intent(
                &game,
                game.pending_selection.as_ref().unwrap(),
                &mask,
                &place_row,
                &entities,
                &[],
                &[],
                0,
            ),
            Some(31)
        );
    }

    #[test]
    fn auto_resolve_digivolve_cost_prefers_explicit_paid_cost() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let synth_idx = game.player(0).hand[0].card_index;
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "Choose which digivolution cost to pay".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    label: "Digivolve for cost 4".to_string(),
                    action_id: 30,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "Digivolve for cost 5".to_string(),
                    action_id: 31,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mut rows = Vec::new();
        let mut step_counter = 0;
        let mut encoded_actions = 0;
        let mut expanded_plan_steps = 0;
        auto_resolve_digivolve_cost_choice(
            &mut game,
            &[],
            0,
            0,
            Some(0),
            Some(5),
            Some("EX13-060"),
            &mut rows,
            &mut step_counter,
            &mut encoded_actions,
            &mut expanded_plan_steps,
        );
        assert_eq!(rows.len(), 1);
        match &rows[0] {
            Row::Selection(sel) => {
                assert_eq!(sel.count, Some(5));
                assert_eq!(sel.engine_action, Some(31));
            }
            other => panic!("expected SelectCountEffect selection row, got {other:?}"),
        }
    }

    #[test]
    fn target_host_hint_only_matches_digivolve_field_prompts_and_queues_front() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        // Play a Digimon onto P0's battle area so action 100 is a valid OwnField target.
        let play_action = 0u16; // first hand card (SYNTH-010)
        game.decode_action(play_action, 0);
        let host_cid = game.player(0).battle_area[0]
            .top_card()
            .card_id(&game.card_data)
            .to_string();
        let synth_idx = game.player(0).battle_area[0].top_card().card_index;

        let mut entities = EntityMap::default();
        entities.by_id.insert("evo-1".to_string(), "EVO-CARD".to_string());
        let resp = AegisDecisionResponse::SelectCards {
            instance_ids: vec!["evo-1".to_string()],
        };

        // 1. Non-digivolve OwnField prompt must NOT be hijacked by target_host_hint.
        game.current_phase = GamePhase::SelectTarget;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::OwnField,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![100],
            is_optional: false,
            prompt: "Choose 1 of your Digimon to gain +5000 DP".to_string(),
            effect_choices: None,
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let mask = build_action_mask(&game, 0);
        let mut plan_queue = VecDeque::new();
        assert!(resolve_decision_response(
            &game,
            &mask,
            &resp,
            Some("EVO-CARD"),
            Some(&host_cid),
            None,
            &entities,
            &mut plan_queue,
        )
        .is_err());

        // 2. Digivolve OwnField prompt matches target_host_hint and pushes inner TargetCardId
        //    to the FRONT of plan_queue ahead of any paused outer TriggerKey.
        game.pending_selection.as_mut().unwrap().prompt =
            "Choose 1 of your Digimon to digivolve".to_string();
        plan_queue.push_back(PendingPlanStep::TriggerKey {
            trigger_key: "OUTER-TRIG".to_string(),
            card_id_hint: Some("OUTER-TRIG".to_string()),
            optional_preset: None,
        });
        let act = resolve_decision_response(
            &game,
            &mask,
            &resp,
            Some("EVO-CARD"),
            Some(&host_cid),
            None,
            &entities,
            &mut plan_queue,
        )
        .expect("digivolve prompt should match target_host_hint");
        assert_eq!(act, 100);
        assert!(matches!(
            plan_queue.front(),
            Some(PendingPlanStep::TargetCardId(c)) if c == "EVO-CARD"
        ));
        assert!(matches!(
            plan_queue.back(),
            Some(PendingPlanStep::TriggerKey { trigger_key, .. }) if trigger_key == "OUTER-TRIG"
        ));
    }

    #[test]
    fn attack_intent_answers_two_step_own_field_may_attack_prompt() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        game.decode_action(0, 0);
        let atk_cid = game.player(0).battle_area[0]
            .top_card()
            .card_id(&game.card_data)
            .to_string();
        let synth_idx = game.player(0).battle_area[0].top_card().card_index;

        game.current_phase = GamePhase::SelectTarget;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::OwnField,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![100],
            is_optional: true,
            prompt: "Select 1 of your Digimon that may attack".to_string(),
            effect_choices: None,
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let mask = build_action_mask(&game, 0);
        let mut entities = EntityMap::default();
        entities.by_id.insert("perm-1".to_string(), atk_cid.clone());
        let row = TraceIntentRow {
            seq: 1,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some(atk_cid),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::Attack {
                attacker_permanent_id: "perm-1".to_string(),
                target: AegisAttackTarget::Player,
                vortex: None,
            },
        };
        let mut plan_queue = VecDeque::new();
        let act = resolve_intent_action(&game, &mask, 0, &row, &entities, &mut plan_queue)
            .expect("Attack should select OwnField attacker slot 0");
        assert_eq!(act, 100);
        assert!(matches!(
            plan_queue.front(),
            Some(PendingPlanStep::AttackAction(a)) if *a == encode_attack(0, SECURITY_TARGET)
        ));
    }

    #[test]
    fn choose_option_refuses_trigger_order_selection() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let synth_idx = game.player(0).hand[0].card_index;
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::TriggerOrder,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "Choose which triggered effect to resolve next".to_string(),
            effect_choices: None,
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let entities = EntityMap::default();
        let resp = AegisDecisionResponse::ChooseOption { option_index: 1 };
        let mut plan_queue = VecDeque::new();
        assert!(resolve_decision_response(
            &game,
            &mask,
            &resp,
            None,
            None,
            None,
            &entities,
            &mut plan_queue,
        )
        .is_err());
    }

    #[test]
    fn effect_choice_matches_trashed_card_name_over_shared_source_card() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let synth_idx = game.player(0).hand[0].card_index;
        let target_cd = game.card_data_for_handle(CardHandle(synth_idx)).unwrap();
        let target_cid = target_cd.card_id.clone();
        let target_name = target_cd.card_name.clone();

        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "Choose 1 option card in digivolution cards to trash".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    label: "Other Option Card".to_string(),
                    action_id: 30,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: format!("Trash {target_name}"),
                    action_id: 31,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let mut entities = EntityMap::default();
        entities.by_id.insert("perm-2".to_string(), target_cid.clone());
        let resp = AegisDecisionResponse::ChooseTargets {
            instance_ids: vec!["perm-2".to_string()],
        };
        let trashed = vec![target_cid];
        let mut plan_queue = VecDeque::new();
        let act = resolve_decision_response(
            &game,
            &mask,
            &resp,
            None,
            None,
            Some(&trashed),
            &entities,
            &mut plan_queue,
        )
        .expect("EffectChoice should match trashed_card_ids by card name");
        assert_eq!(act, 31);
    }

    #[test]
    fn same_card_trigger_order_uses_ir_effect_ordinal() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let synth_idx = game.player(0).hand[0].card_index;
        let cid = game
            .card_data_for_handle(CardHandle(synth_idx))
            .unwrap()
            .card_id
            .clone();

        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::TriggerOrder,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "Choose which triggered effect to resolve next".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    label: "First WD effect".to_string(),
                    action_id: 30,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "Second WD effect".to_string(),
                    action_id: 31,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let trace_rows = vec![TraceRow::Intent(TraceIntentRow {
            seq: 2,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some(cid.clone()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: format!("{cid}/ir-7-1"),
                response: AegisDecisionResponse::Optional { accept: true },
            },
        })];
        let ord = upcoming_trigger_ordinal_for_card(&trace_rows, &[false], 0, 0, &cid);
        assert_eq!(ord, Some(1));
        let act = match_trigger_choice(&game, &mask, &cid, Some(&cid), false, ord, None)
            .expect("ordinal 1 should select second same-card trigger");
        assert_eq!(act, 31);
    }

    #[test]
    fn find_decline_effect_choice_selects_explicit_dont_branch() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let synth_idx = game.player(0).hand[0].card_index;
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "Place this card face up as the bottom security card?".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    label: "Place face up as bottom security".to_string(),
                    action_id: 30,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "Don't place".to_string(),
                    action_id: 31,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        assert_eq!(
            find_decline_effect_choice(game.pending_selection.as_ref().unwrap(), &mask),
            Some(31)
        );
    }

    #[test]
    fn optional_own_field_prefers_slot_matching_immediate_next_attack() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        game.memory = 10;
        // Play two Digimon into P0's battle area (slot 0 and slot 1).
        game.decode_action(0, 0);
        game.decode_action(0, 0);
        // Distinct second slot card_id check: use slot 1's actual card_id and bind perm-10.
        let slot1_cid = game.player(0).battle_area[1]
            .top_card()
            .card_id(&game.card_data)
            .to_string();
        let synth_idx = game.player(0).battle_area[0].top_card().card_index;

        let mut entities = EntityMap::default();
        entities.bind_permanent("perm-10", 0, &game.player(0).battle_area[1]);

        game.current_phase = GamePhase::SelectTarget;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::OwnField,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![100, 101],
            is_optional: false,
            prompt: "Choose 1 of your Digimon to gain <Rush>".to_string(),
            effect_choices: None,
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Option,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let mask = build_action_mask(&game, 0);
        let trace_rows = vec![TraceRow::Intent(TraceIntentRow {
            seq: 2,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some(slot1_cid),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::Attack {
                attacker_permanent_id: "perm-10".to_string(),
                target: AegisAttackTarget::Player,
                vortex: None,
            },
        })];
        assert_eq!(
            preferred_own_field_slot_for_next_attack(
                &game,
                &mask,
                &trace_rows,
                &[false],
                0,
                0,
                &entities,
            ),
            Some(101)
        );
    }

    #[test]
    fn material_set_matches_assembly_trash_materials_in_any_order() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        // Move two distinct cards from P0's hand into trash so TRASH_EFFECT_START + 0/1 exist.
        let c0 = game.player_mut(0).hand.remove(0);
        let c1 = game.player_mut(0).hand.remove(0);
        let cid0 = c0.card_id(&game.card_data).to_string();
        let cid1 = c1.card_id(&game.card_data).to_string();
        let src_idx = c0.card_index;
        game.player_mut(0).trash.push(c0);
        game.player_mut(0).trash.push(c1);

        // Engine only offers trash slot 1 on step 0, even though MaterialSet lists [cid0, cid1].
        game.current_phase = GamePhase::SelectMaterial;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::Material,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![TRASH_EFFECT_START + 1],
            is_optional: true,
            prompt: "Select Assembly material".to_string(),
            effect_choices: None,
            source_card: CardHandle(src_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });

        let mut plan_queue = VecDeque::new();
        plan_queue.push_back(PendingPlanStep::MaterialSet(vec![cid0.clone(), cid1.clone()]));
        let mut rows = Vec::new();
        let mut step_counter = 0;
        let mut encoded = 0;
        let mut expanded = 0;
        drain_plan_queue(
            &mut game,
            &[],
            0,
            &EntityMap::default(),
            &mut plan_queue,
            &mut rows,
            &mut step_counter,
            &mut encoded,
            &mut expanded,
        );
        assert_eq!(encoded, 1);
        assert_eq!(expanded, 1);
        match &rows[0] {
            Row::Action(a) => assert_eq!(a.action_id, TRASH_EFFECT_START + 1),
            other => panic!("expected ActionRow, got {other:?}"),
        }
    }

    #[test]
    fn pick_effect_choice_honors_trashed_security_seat() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let synth_idx = game.player(0).hand[0].card_index;
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "Trash top security card of which player?".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    label: "Trash your top security card".to_string(),
                    action_id: 30,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "Trash opponent's top security card".to_string(),
                    action_id: 31,
                    source_card: Some(CardHandle(synth_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(synth_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let pending = game.pending_selection.as_ref().unwrap();
        let row_opp = TraceIntentRow {
            seq: 1,
            seat: 0,
            memory_before: None,
            resolved_card_id: None,
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: Some(1),
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "opt-1".to_string(),
                response: AegisDecisionResponse::Optional { accept: true },
            },
        };
        assert_eq!(
            pick_effect_choice_for_intent(
                &game,
                pending,
                &mask,
                &row_opp,
                &EntityMap::default(),
                &[],
                &[],
                0,
            ),
            Some(31)
        );
        let mut row_own = row_opp.clone();
        row_own.trashed_security_seat = Some(0);
        assert_eq!(
            pick_effect_choice_for_intent(
                &game,
                pending,
                &mask,
                &row_own,
                &EntityMap::default(),
                &[],
                &[],
                0,
            ),
            Some(30)
        );
    }

    #[test]
    fn next_intent_is_select_cards_skips_consecutive_optional_hints() {
        let make_opt = |seq: u32| {
            TraceRow::Intent(TraceIntentRow {
                seq,
                seat: 0,
                memory_before: None,
                resolved_card_id: Some("BT1-010".to_string()),
                resolved_target_card_id: None,
                resolved_ids: HashMap::new(),
                from_zone: None,
                trashed_card_ids: None,
                paid_cost: None,
                trashed_security_seat: None,
                de_digivolve_count: None,
                intent: AegisIntent::RespondDecision {
                    decision_id: format!("opt-{seq}"),
                    response: AegisDecisionResponse::Optional { accept: true },
                },
            })
        };
        let trace_rows = vec![
            make_opt(1),
            make_opt(2),
            TraceRow::Intent(TraceIntentRow {
                seq: 3,
                seat: 0,
                memory_before: None,
                resolved_card_id: Some("BT1-010".to_string()),
                resolved_target_card_id: None,
                resolved_ids: HashMap::new(),
                from_zone: Some("trash".to_string()),
                trashed_card_ids: None,
                paid_cost: None,
                trashed_security_seat: None,
                de_digivolve_count: None,
                intent: AegisIntent::RespondDecision {
                    decision_id: "eff-play-3".to_string(),
                    response: AegisDecisionResponse::SelectCards {
                        instance_ids: vec!["BT1-010".to_string()],
                    },
                },
            }),
        ];
        assert!(next_intent_is_select_cards(
            &trace_rows,
            &[false, false, false],
            0,
            0
        ));
    }

    #[test]
    fn upcoming_trigger_ordinal_stops_at_first_non_ir_same_card_decision() {
        let trace_rows = vec![
            TraceRow::Intent(TraceIntentRow {
                seq: 1,
                seat: 0,
                memory_before: None,
                resolved_card_id: Some("BT1-010".to_string()),
                resolved_target_card_id: None,
                resolved_ids: HashMap::new(),
                from_zone: None,
                trashed_card_ids: None,
                paid_cost: None,
                trashed_security_seat: None,
                de_digivolve_count: None,
                intent: AegisIntent::RespondDecision {
                    decision_id: "BT1-010/reveal-six".to_string(),
                    response: AegisDecisionResponse::Optional { accept: true },
                },
            }),
            TraceRow::Intent(TraceIntentRow {
                seq: 2,
                seat: 0,
                memory_before: None,
                resolved_card_id: Some("BT1-010".to_string()),
                resolved_target_card_id: None,
                resolved_ids: HashMap::new(),
                from_zone: None,
                trashed_card_ids: None,
                paid_cost: None,
                trashed_security_seat: None,
                de_digivolve_count: None,
                intent: AegisIntent::RespondDecision {
                    decision_id: "BT1-010/ir-7-1".to_string(),
                    response: AegisDecisionResponse::Optional { accept: true },
                },
            }),
        ];
        assert_eq!(
            upcoming_trigger_ordinal_for_card(&trace_rows, &[false, false], 0, 0, "BT1-010"),
            None
        );
    }

    #[test]
    fn optional_before_pay_cost_prompt_rejects_unrelated_card_hint() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::{EffectSourceKind, EffectTiming};
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let src_idx = game.player(0).hand[0].card_index;
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30],
            is_optional: true,
            prompt: "Use Tomoro Tenma to reduce Option-use cost?".to_string(),
            effect_choices: Some(vec![EffectChoiceEntry {
                label: "Tomoro Tenma (-1)".to_string(),
                action_id: 30,
                source_card: Some(CardHandle(src_idx)),
                source_kind: Some(EffectSourceKind::Tamer),
                timing: Some(EffectTiming::BeforePayCost),
                keyword: None,
                is_optional: true,
                count_choice: None,
                observation_metadata: Default::default(),
            }]),
            source_card: CardHandle(src_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Tamer,
            callback: Box::new(|_, _| {}),
            on_decline: Some(Box::new(|_| {})),
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let err = resolve_optional_prompt(&game, &mask, true, Some("OTHER-999"))
            .expect_err("unrelated card must not hijack optional BeforePayCost prompt");
        assert!(err.contains("OTHER-999"));
    }

    #[test]
    fn pick_count_choice_honors_de_digivolve_count_hint() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::count_choice::{
            CountChoiceMetadata, CountChoiceOperation, CountChoiceValue,
        };
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let src_idx = game.player(0).hand[0].card_index;
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "<De-Digivolve>: declare how many cards to trash".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    label: "1".to_string(),
                    action_id: 30,
                    source_card: Some(CardHandle(src_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: Some(CountChoiceMetadata {
                        operation: CountChoiceOperation::Commit(CountChoiceValue {
                            declared: 1,
                            payable: 1,
                        }),
                        page_index: 0,
                        page_count: 1,
                        host: None,
                    }),
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "2".to_string(),
                    action_id: 31,
                    source_card: Some(CardHandle(src_idx)),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: Some(CountChoiceMetadata {
                        operation: CountChoiceOperation::Commit(CountChoiceValue {
                            declared: 2,
                            payable: 2,
                        }),
                        page_index: 0,
                        page_count: 1,
                        host: None,
                    }),
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(src_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let pending = game.pending_selection.as_ref().unwrap();
        let row = TraceIntentRow {
            seq: 1,
            seat: 0,
            memory_before: None,
            resolved_card_id: None,
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: Some(1),
            intent: AegisIntent::RespondDecision {
                decision_id: "dedigi-1".to_string(),
                response: AegisDecisionResponse::ChooseTargets {
                    instance_ids: vec!["perm-1".to_string()],
                },
            },
        };
        assert_eq!(
            pick_count_choice_for_intent(pending, &mask, &row, &[], &[], 0),
            Some(30)
        );
        let mut row2 = row.clone();
        row2.de_digivolve_count = Some(2);
        assert_eq!(
            pick_count_choice_for_intent(pending, &mask, &row2, &[], &[], 0),
            Some(31)
        );
    }

    #[test]
    fn match_selection_card_in_zone_prefers_trash_over_hand() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let dup_cid = game.player(0).hand[0].card_id(&game.card_data).to_string();
        // Move a second copy of the same card_id into P0's trash so both hand[0] and trash[0] match.
        let trash_pos = game
            .player(0)
            .hand
            .iter()
            .enumerate()
            .skip(1)
            .find_map(|(i, c)| (c.card_id(&game.card_data) == dup_cid).then_some(i))
            .expect("synthetic deck has duplicate cards in hand");
        let moved = game.player_mut(0).hand.remove(trash_pos);
        let src_idx = moved.card_index;
        game.player_mut(0).trash.push(moved);

        game.current_phase = GamePhase::SelectHand;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::UnionZone {
                zones: digimon_engine::selection::UnionZoneSet(0b0011),
            },
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![PLAY_HAND_START, TRASH_EFFECT_START],
            is_optional: true,
            prompt: "Select 1 card from hand or trash".to_string(),
            effect_choices: None,
            source_card: CardHandle(src_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let mask = build_action_mask(&game, 0);
        assert_eq!(
            match_selection_card_in_zone(&game, &mask, &dup_cid, Some("trash")).unwrap(),
            TRASH_EFFECT_START
        );
        assert_eq!(
            match_selection_card_in_zone(&game, &mask, &dup_cid, Some("hand")).unwrap(),
            PLAY_HAND_START
        );
    }

    #[test]
    fn end_phase_rejected_for_non_turn_player() {
        let (_db, game) = setup_main_phase_game();
        let mask = build_action_mask(&game, 1);
        let row = TraceIntentRow {
            seq: 1,
            seat: 1,
            memory_before: None,
            resolved_card_id: None,
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::EndPhase {
                phase: Some("End".to_string()),
            },
        };
        let err = resolve_intent_action(
            &game,
            &mask,
            1,
            &row,
            &EntityMap::default(),
            &mut VecDeque::new(),
        )
        .expect_err("EndPhase for non-turn player must be rejected");
        assert!(err.contains("turn_player"));
    }

    #[test]
    fn pick_effect_choice_matches_rev_place_and_rev_pick() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "Add to hand or place under a Tamer?".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    action_id: 30,
                    label: "Add 1 revealed card to your hand".to_string(),
                    source_card: None,
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    action_id: 31,
                    label: "Place 1 revealed card face down under a Tamer".to_string(),
                    source_card: None,
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let mask = build_action_mask(&game, 0);
        let pending = game.pending_selection.as_ref().unwrap();

        let mk_row = |did: &str| TraceIntentRow {
            seq: 1,
            seat: 0,
            memory_before: None,
            resolved_card_id: None,
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: did.to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec!["BT25-041".to_string()],
                },
            },
        };
        assert_eq!(
            pick_effect_choice_for_intent(
                &game,
                pending,
                &mask,
                &mk_row("rev-place-10"),
                &EntityMap::default(),
                &[],
                &[],
                0,
            ),
            Some(31)
        );
        assert_eq!(
            pick_effect_choice_for_intent(
                &game,
                pending,
                &mask,
                &mk_row("rev-pick-11"),
                &EntityMap::default(),
                &[],
                &[],
                0,
            ),
            Some(30)
        );
    }

    #[test]
    fn resolve_optional_false_declines_yes_no_effect_choice() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "Place top card of deck under Tamer?".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    action_id: 30,
                    label: "Place under Tamer".to_string(),
                    source_card: None,
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    action_id: 31,
                    label: "Don't place".to_string(),
                    source_card: None,
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let mask = build_action_mask(&game, 0);
        assert_eq!(resolve_optional_prompt(&game, &mask, false, None).unwrap(), 31);
    }

    #[test]
    fn arts_evo_refuses_non_arts_digivolve_own_field() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        game.current_phase = GamePhase::SelectTarget;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::OwnField,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![100],
            is_optional: true,
            prompt: "Choose 1 of your Digimon to gain <Rush>".to_string(),
            effect_choices: None,
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Option,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let mask = build_action_mask(&game, 0);
        let row = TraceIntentRow {
            seq: 1,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("BT25-049".to_string()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "arts-evo-201".to_string(),
                response: AegisDecisionResponse::ChooseTargets {
                    instance_ids: vec!["perm-15".to_string()],
                },
            },
        };
        let err = resolve_intent_action(
            &game,
            &mask,
            0,
            &row,
            &EntityMap::default(),
            &mut VecDeque::new(),
        )
        .expect_err("arts-evo-* must not consume non-Arts Digivolve OwnField");
        assert!(err.contains("arts-evo"));
    }

    #[test]
    fn resolve_optional_true_refuses_effect_attack_selection() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        game.current_phase = GamePhase::SelectTarget;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::Target,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![encode_attack(0, SECURITY_TARGET)],
            is_optional: true,
            prompt: "Choose an attack target (may attack)".to_string(),
            effect_choices: None,
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Option,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let mask = build_action_mask(&game, 0);
        assert!(resolve_optional_prompt(&game, &mask, true, Some("BT25-057")).is_err());
        assert_eq!(resolve_optional_prompt(&game, &mask, false, None).unwrap(), PASS);
    }

    #[test]
    fn trashed_card_ids_prefers_source_zone_over_hand_in_union_zone() {
        use digimon_engine::action::space::encode_source_select;
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::permanent::Permanent;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let dup_cid = game.player(0).hand[0].card_id(&game.card_data).to_string();
        let src_pos = game
            .player(0)
            .hand
            .iter()
            .enumerate()
            .skip(1)
            .find_map(|(i, c)| (c.card_id(&game.card_data) == dup_cid).then_some(i))
            .expect("synthetic deck has duplicate cards in hand");
        let under_card = game.player_mut(0).hand.remove(src_pos);
        let top_card = game.player_mut(0).hand.pop().expect("hand card for top");
        let src_idx = under_card.card_index;
        let mut perm = Permanent::new(top_card, 0);
        perm.card_sources.insert(0, under_card);
        game.player_mut(0).battle_area.push(perm);

        let src_action = encode_source_select(0, 0).expect("valid source select action");
        game.current_phase = GamePhase::SelectUnion;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::UnionZone {
                zones: digimon_engine::selection::UnionZoneSet(0b0101),
            },
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![PLAY_HAND_START, src_action],
            is_optional: false,
            prompt: "Trash 1 Option card from your hand or your Digimon's digivolution cards"
                .to_string(),
            effect_choices: None,
            source_card: CardHandle(src_idx),
            source_permanent: None,
            source_kind: EffectSourceKind::Tamer,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let mask = build_action_mask(&game, 0);
        let mut plan = VecDeque::new();
        let resp = AegisDecisionResponse::ChooseTargets {
            instance_ids: vec!["perm-10".to_string()],
        };
        let mut entities_with_perm = EntityMap::default();
        entities_with_perm
            .by_id
            .insert("perm-10".to_string(), "BT25-082".to_string());
        let picked = resolve_decision_response_with_zone(
            &game,
            &mask,
            &resp,
            Some("BT25-082"),
            None,
            Some(&[dup_cid]),
            None,
            &entities_with_perm,
            &mut plan,
        )
        .unwrap();
        assert_eq!(picked, src_action);
    }

    #[test]
    fn eot_optional_refuses_main_phase_replacement() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::Replacement,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![59],
            is_optional: true,
            prompt: "You may activate EX13-060's triggered effect".to_string(),
            effect_choices: None,
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let mask = build_action_mask(&game, 0);
        let row = TraceIntentRow {
            seq: 138,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("EX13-060".to_string()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "EX13-060/ir-3-0".to_string(),
                response: AegisDecisionResponse::Optional { accept: true },
            },
        };
        let err = resolve_intent_action(
            &game,
            &mask,
            0,
            &row,
            &EntityMap::default(),
            &mut VecDeque::new(),
        )
        .expect_err("End-of-Turn /ir-3- optional must not accept Main-phase Replacement");
        assert!(err.contains("end-of-turn"));
    }

    #[test]
    fn count_capped_multi_select_matches_field_permanent_slots() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::permanent::Permanent;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let opp_card = game.player_mut(1).hand.pop().expect("opp hand card");
        let opp_cid = opp_card.card_id(&game.card_data).to_string();
        game.player_mut(1)
            .battle_area
            .push(Permanent::new(opp_card, 0));

        game.current_phase = GamePhase::SelectBudgeted;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::CountCappedMultiSelect {
                min: 1,
                max: 3,
                picked: 0,
                distinct: false,
            },
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![100],
            is_optional: false,
            prompt: "Delete up to 3 of your opponent's Digimon".to_string(),
            effect_choices: None,
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(1),
        });
        let mask = build_action_mask(&game, 0);
        assert_eq!(match_selection_card(&game, &mask, &opp_cid).unwrap(), 100);
        // Mirror engine installers where `zone_owner` is `None` on opponent-targeting
        // `CountCappedMultiSelect` prompts.
        game.pending_selection.as_mut().unwrap().zone_owner = None;
        assert_eq!(match_selection_card(&game, &mask, &opp_cid).unwrap(), 100);
    }

    #[test]
    fn pick_effect_choice_does_not_scan_past_concrete_decision() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31, 32],
            is_optional: false,
            prompt: "Will you pay the cost to play or use a [Glowing Dawn] card?".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    action_id: 30,
                    label: "Add your top security card to the hand".to_string(),
                    source_card: None,
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    action_id: 31,
                    label: "Trash a bottom face-down card under a Tamer".to_string(),
                    source_card: None,
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    action_id: 32,
                    label: "Don't pay the cost".to_string(),
                    source_card: None,
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let mask = build_action_mask(&game, 0);
        let pending = game.pending_selection.as_ref().unwrap();
        let cur_row = TraceIntentRow {
            seq: 185,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("ST23-10".to_string()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: Some("hand".to_string()),
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "eff-play-185".to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec!["ST23-10".to_string()],
                },
            },
        };
        let later_place_row = TraceRow::Intent(TraceIntentRow {
            seq: 187,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("BT25-090".to_string()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: Some("hand".to_string()),
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "place-hand-187".to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec!["BT25-090".to_string()],
                },
            },
        });
        let rows = vec![later_place_row];
        let consumed = vec![false];
        assert_eq!(
            pick_effect_choice_for_intent(
                &game,
                pending,
                &mask,
                &cur_row,
                &EntityMap::default(),
                &rows,
                &consumed,
                0,
            ),
            Some(30)
        );
    }

    #[test]
    fn own_field_disambiguates_duplicate_permanents_by_trashed_bottom_source() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::permanent::Permanent;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        // Build two identical top-card permanents in slots 0 and 1 with distinct bottom sources.
        let top_cid = game.player(0).hand[0].card_id(&game.card_data).to_string();
        let top0 = game.player_mut(0).hand.remove(0);
        let top1_pos = game
            .player(0)
            .hand
            .iter()
            .position(|c| c.card_id(&game.card_data) == top_cid)
            .expect("second copy of top card");
        let top1 = game.player_mut(0).hand.remove(top1_pos);
        // Pull src1 from digitama_deck so its card_id is guaranteed distinct from src0.
        let src0 = game.player_mut(0).hand.remove(0);
        let src0_cid = src0.card_id(&game.card_data).to_string();
        let src1 = game
            .player_mut(0)
            .digitama_deck
            .pop()
            .expect("digitama deck has egg card");
        let src1_cid = src1.card_id(&game.card_data).to_string();
        assert_ne!(src0_cid, src1_cid);

        let mut p0 = Permanent::new(top0, 0);
        p0.card_sources.insert(0, src0);
        let mut p1 = Permanent::new(top1, 0);
        p1.card_sources.insert(0, src1);
        game.player_mut(0).battle_area.push(p0);
        game.player_mut(0).battle_area.push(p1);

        game.current_phase = GamePhase::SelectTarget;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::OwnField,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![100, 101],
            is_optional: false,
            prompt: "Choose a Tamer to trash a face-down card from under".to_string(),
            effect_choices: None,
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let mask = build_action_mask(&game, 0);
        let mut entities = EntityMap::default();
        entities.by_id.insert("perm-12".to_string(), top_cid.clone());
        let resp = AegisDecisionResponse::ChooseTargets {
            instance_ids: vec!["perm-12".to_string()],
        };
        let picked = resolve_decision_response_with_zone(
            &game,
            &mask,
            &resp,
            Some(&top_cid),
            None,
            Some(&[src1_cid]),
            None,
            &entities,
            &mut VecDeque::new(),
        )
        .unwrap();
        assert_eq!(picked, 101);
    }

    #[test]
    fn battle_vs_breeding_area_effect_choice_selects_matching_area() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::permanent::Permanent;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let breeding_card = game
            .player_mut(0)
            .digitama_deck
            .pop()
            .expect("digitama deck has egg");
        let breeding_cid = breeding_card.card_id(&game.card_data).to_string();
        game.player_mut(0).breeding_area = Some(Permanent::new(breeding_card, 0));

        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "Choose a Digimon's area to digivolve".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    label: "Battle Area".to_string(),
                    action_id: 30,
                    source_card: None,
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "Breeding Area".to_string(),
                    action_id: 31,
                    source_card: None,
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let mask = build_action_mask(&game, 0);
        let pending = game.pending_selection.as_ref().unwrap();
        let cur_row = TraceIntentRow {
            seq: 10,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("EX12-001".to_string()),
            resolved_target_card_id: Some(breeding_cid),
            resolved_ids: HashMap::new(),
            from_zone: Some("hand".to_string()),
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "eff-evo-10".to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec!["EX12-001".to_string()],
                },
            },
        };
        assert_eq!(
            pick_effect_choice_for_intent(
                &game,
                pending,
                &mask,
                &cur_row,
                &EntityMap::default(),
                &[],
                &[],
                0,
            ),
            Some(31)
        );
    }

    #[test]
    fn counter_timing_matches_field_counter_permanent() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::permanent::Permanent;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let field_card = game.player_mut(0).hand.remove(0);
        let field_cid = field_card.card_id(&game.card_data).to_string();
        game.player_mut(0).battle_area.push(Permanent::new(field_card, 0));

        game.current_phase = GamePhase::CounterTiming;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::Hand,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![100, PASS],
            is_optional: true,
            prompt: "Counter timing".to_string(),
            effect_choices: None,
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let row = TraceIntentRow {
            seq: 68,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some(field_cid.clone()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondCounter {
                source_instance_id: Some(field_cid),
                effect_key: Some("counter-key".to_string()),
            },
        };
        let action = resolve_intent_action(
            &game,
            &mask,
            0,
            &row,
            &EntityMap::default(),
            &mut VecDeque::new(),
        )
        .unwrap();
        assert_eq!(action, 100);
    }

    #[test]
    fn optional_accept_rejects_mismatched_own_field_attack_prompt() {
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::permanent::Permanent;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let src_card = game.player_mut(0).hand.remove(0);
        let src_handle = src_card.handle();
        let src_cid = src_card.card_id(&game.card_data).to_string();
        game.player_mut(0).battle_area.push(Permanent::new(src_card, 0));

        game.current_phase = GamePhase::SelectTarget;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::OwnField,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![100, PASS],
            is_optional: true,
            prompt: "Choose 1 other [SW] Digimon to gain Alliance and attack".to_string(),
            effect_choices: None,
            source_card: src_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let mask = build_action_mask(&game, 0);
        assert!(resolve_optional_prompt(&game, &mask, true, Some("UNRELATED-999")).is_err());
        assert_eq!(
            resolve_optional_prompt(&game, &mask, true, Some(&src_cid)).unwrap(),
            100
        );
    }

    #[test]
    fn auto_resolve_digivolve_cost_choice_picks_burst_route_for_upcoming_hand_play() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::permanent::Permanent;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let tamer0 = game.player_mut(0).hand.remove(0);
        let tamer1 = game
            .player_mut(0)
            .digitama_deck
            .pop()
            .expect("digitama deck has distinct card");
        let tamer1_cid = tamer1.card_id(&game.card_data).to_string();
        game.player_mut(0).battle_area.push(Permanent::new(tamer0, 0));
        game.player_mut(0).battle_area.push(Permanent::new(tamer1, 0));

        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31, 32],
            is_optional: false,
            prompt: "Choose which digivolution cost to pay".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    label: "Burst Digivolve for cost 0 (return [Marcus Damon] in slot 0 to the hand)"
                        .to_string(),
                    action_id: 30,
                    source_card: None,
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "Burst Digivolve for cost 0 (return [Marcus Damon] in slot 1 to the hand)"
                        .to_string(),
                    action_id: 31,
                    source_card: None,
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: "Digivolve for cost 5".to_string(),
                    action_id: 32,
                    source_card: None,
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: false,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|g, _| {
                g.current_phase = GamePhase::Main;
            }),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });

        let trace_rows = vec![TraceRow::Intent(TraceIntentRow {
            seq: 123,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some(tamer1_cid.clone()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: Some("hand".to_string()),
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "eff-play-123".to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec![tamer1_cid.clone()],
                },
            },
        })];
        let mut rows = Vec::new();
        let mut step_counter = 0;
        let mut encoded = 0;
        let mut expanded = 0;
        auto_resolve_digivolve_cost_choice(
            &mut game,
            &trace_rows,
            0,
            0,
            Some(0),
            Some(0),
            Some("BT25-104"),
            &mut rows,
            &mut step_counter,
            &mut encoded,
            &mut expanded,
        );
        assert_eq!(rows.len(), 1);
        match &rows[0] {
            Row::Selection(sel) => {
                assert_eq!(sel.mechanic.as_deref(), Some("burst"));
                assert_eq!(sel.engine_action, Some(31));
                assert_eq!(sel.targets.as_ref().map(|t| t[0].frame), Some(1));
                assert_eq!(sel.card_ids.as_deref(), Some(&[tamer1_cid][..]));
            }
            other => panic!("expected burst SelectionRow, got {other:?}"),
        }
    }

    #[test]
    fn drain_plan_queue_yields_optional_trigger_key_before_top_level_intent() {
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let src_handle = game.player(0).hand[0].handle();
        let src_cid = game.player(0).hand[0].card_id(&game.card_data).to_string();

        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::TriggerOrder,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, PASS],
            is_optional: true,
            prompt: "Choose which triggered effect to resolve next (1 pending)".to_string(),
            effect_choices: Some(vec![EffectChoiceEntry {
                label: "Optional trigger".to_string(),
                action_id: 30,
                source_card: Some(src_handle),
                source_kind: None,
                timing: None,
                keyword: None,
                is_optional: true,
                count_choice: None,
                observation_metadata: Default::default(),
            }]),
            source_card: src_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });

        let trace_rows = vec![TraceRow::Intent(TraceIntentRow {
            seq: 120,
            seat: 0,
            memory_before: Some(0),
            resolved_card_id: Some(src_cid.clone()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: Some("hand".to_string()),
            trashed_card_ids: None,
            paid_cost: Some(0),
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::Digivolve {
                permanent_id: "perm-11".to_string(),
                instance_id: src_cid.clone(),
                use_blast_digivolve: Some(false),
            },
        })];
        let mut plan_queue = VecDeque::from([PendingPlanStep::TriggerKey {
            trigger_key: src_cid.clone(),
            card_id_hint: Some(src_cid),
            optional_preset: None,
        }]);
        let mut rows = Vec::new();
        let mut step_counter = 0;
        let mut encoded = 0;
        let mut expanded = 0;
        drain_plan_queue(
            &mut game,
            &trace_rows,
            0,
            &EntityMap::default(),
            &mut plan_queue,
            &mut rows,
            &mut step_counter,
            &mut encoded,
            &mut expanded,
        );
        // Should yield without firing the optional trigger before the top-level Digivolve.
        assert!(rows.is_empty());
        assert_eq!(plan_queue.len(), 1);
        assert!(game.pending_selection.is_some());
    }

    #[test]
    fn any_field_selection_uses_encode_attack_absolute_player_slot() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let p0_card = game.players[0].hand.remove(0);
        let p0_cid = p0_card.card_id(&game.card_data).to_string();
        game.players[0]
            .battle_area
            .push(digimon_engine::permanent::Permanent::new(p0_card, 1));
        let mut p1_card = game.players[1].hand.remove(0);
        let distinct_data_idx = game
            .card_data
            .iter()
            .position(|cd| cd.card_id != p0_cid)
            .expect("card_data has a second card");
        p1_card.data_index = distinct_data_idx;
        let p1_cid = p1_card.card_id(&game.card_data).to_string();
        game.players[1]
            .battle_area
            .push(digimon_engine::permanent::Permanent::new(p1_card, 1));

        let p0_act = encode_attack(0, 0); // 100
        let p1_act = encode_attack(1, 0); // 115
        game.current_phase = GamePhase::SelectTarget;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::AnyField,
            selecting_player: 1,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![p0_act, p1_act],
            is_optional: false,
            prompt: "Choose 1 Digimon".to_string(),
            effect_choices: None,
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 1);
        assert_eq!(match_selection_card(&game, &mask, &p0_cid).unwrap(), p0_act);
        assert_eq!(match_selection_card(&game, &mask, &p1_cid).unwrap(), p1_act);
    }

    #[test]
    fn optional_accept_rejects_mismatched_hand_and_count_capped_multiselect() {
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let src_handle = game.player(0).hand[0].handle();
        let src_cid = game.player(0).hand[0].card_id(&game.card_data).to_string();
        let other_cid = if src_cid == "BT1-001" {
            "BT1-002"
        } else {
            "BT1-001"
        };

        game.current_phase = GamePhase::SelectHand;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::Hand,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![0, PASS],
            is_optional: true,
            prompt: "You may play 1 card from hand".to_string(),
            effect_choices: None,
            source_card: src_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        assert!(resolve_optional_prompt(&game, &mask, true, Some(other_cid)).is_err());
        assert_eq!(
            resolve_optional_prompt(&game, &mask, true, Some(&src_cid)).unwrap(),
            0
        );

        game.current_phase = GamePhase::SelectBudgeted;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::CountCappedMultiSelect {
                min: 0,
                max: 2,
                picked: 0,
                distinct: false,
            },
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![0, PASS],
            is_optional: true,
            prompt: "Discard cards until 5 left".to_string(),
            effect_choices: None,
            source_card: src_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        assert!(resolve_optional_prompt(&game, &mask, true, Some(other_cid)).is_err());
    }

    #[test]
    fn match_trigger_choice_prefers_matching_keyword_entry() {
        use digimon_engine::enums::{EffectSourceKind, Keyword};
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let src_handle = game.player(0).hand[0].handle();
        let src_cid = game.player(0).hand[0].card_id(&game.card_data).to_string();

        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::TriggerOrder,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "Choose which triggered effect to resolve next (2 pending)".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    label: format!("{src_cid} slot 5 (optional)"),
                    action_id: 30,
                    source_card: Some(src_handle),
                    source_kind: None,
                    timing: None,
                    keyword: None,
                    is_optional: true,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    label: format!("{src_cid} slot 0 (optional)"),
                    action_id: 31,
                    source_card: Some(src_handle),
                    source_kind: None,
                    timing: None,
                    keyword: Some(Keyword::Raid),
                    is_optional: true,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: src_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let trace_rows = vec![TraceRow::Intent(TraceIntentRow {
            seq: 134,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some(src_cid.clone()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "s0-abc/keyword/Raid".to_string(),
                response: AegisDecisionResponse::Optional { accept: true },
            },
        })];
        let kw = upcoming_trigger_keyword_for_card(&trace_rows, &[false], 0, 0, &src_cid);
        assert_eq!(kw.as_deref(), Some("raid"));
        let act = match_trigger_choice(&game, &mask, &src_cid, Some(&src_cid), false, None, kw.as_deref())
            .expect("Raid keyword hint should pick action 31 over non-keyword action 30");
        assert_eq!(act, 31);
    }

    #[test]
    fn decline_if_optional_does_not_decline_fresh_multipick() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        game.current_phase = GamePhase::SelectBudgeted;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::CountCappedMultiSelect {
                min: 0,
                max: 2,
                picked: 0,
                distinct: true,
            },
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![0, PASS],
            is_optional: true,
            prompt: "You may play up to 2 Digimon from your trash".to_string(),
            effect_choices: None,
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mut plan_queue = VecDeque::from([PendingPlanStep::DeclineIfOptional]);
        let mut rows = Vec::new();
        let mut step_counter = 0;
        let mut encoded = 0;
        let mut expanded = 0;
        drain_plan_queue(
            &mut game,
            &[],
            0,
            &EntityMap::default(),
            &mut plan_queue,
            &mut rows,
            &mut step_counter,
            &mut encoded,
            &mut expanded,
        );
        // Fresh multi-pick (picked == 0) must stay open and leftover DeclineIfOptional is dropped.
        assert!(rows.is_empty());
        assert!(plan_queue.is_empty());
        assert!(game.pending_selection.is_some());
    }

    #[test]
    fn trash_deck_return_rejects_eff_play_and_preserves_needed_trash_cards() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let card0 = game.players[0].hand.remove(0);
        let card1 = game.players[0].hand.remove(0);
        let needed_cid = card0.card_id(&game.card_data).to_string();
        let spare_cid = card1.card_id(&game.card_data).to_string();
        game.players[0].trash.push(card0);
        game.players[0].trash.push(card1);

        let a0 = TRASH_EFFECT_START;
        let a1 = TRASH_EFFECT_START + 1;
        game.current_phase = GamePhase::SelectBudgeted;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::CountCappedMultiSelect {
                min: 3,
                max: 3,
                picked: 0,
                distinct: false,
            },
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![a0, a1],
            is_optional: false,
            prompt: "Return 3 cards from your trash to the bottom of your deck".to_string(),
            effect_choices: None,
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let mut resolved_ids = HashMap::new();
        resolved_ids.insert("hidden-s0-1".to_string(), needed_cid.clone());
        let play_row = TraceIntentRow {
            seq: 101,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some(needed_cid.clone()),
            resolved_target_card_id: None,
            resolved_ids,
            from_zone: Some("trash".to_string()),
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "eff-play-101".to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec!["hidden-s0-1".to_string()],
                },
            },
        };
        let mut entities = EntityMap::default();
        entities.absorb(&play_row);
        assert!(resolve_intent_action(
            &game,
            &mask,
            0,
            &play_row,
            &entities,
            &mut VecDeque::new(),
        )
        .is_err());

        let trace_rows = vec![TraceRow::Intent(play_row)];
        let chosen = pick_unrecorded_trash_return_action(
            &game,
            game.pending_selection.as_ref().unwrap(),
            &mask,
            0,
            &trace_rows,
            &[false],
            0,
            &EntityMap::default(),
        );
        if needed_cid != spare_cid {
            assert_eq!(chosen, Some(a1));
        } else {
            assert_eq!(chosen, Some(a0));
        }
    }

    #[test]
    fn material_set_discarded_when_selection_transitions_to_target() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let card = game.players[0].hand.remove(0);
        let cid = card.card_id(&game.card_data).to_string();
        game.players[0]
            .battle_area
            .push(digimon_engine::permanent::Permanent::new(card, 0));
        let atk_action = encode_attack(0, SECURITY_TARGET);
        game.current_phase = GamePhase::SelectTarget;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::Target,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![atk_action, PASS],
            is_optional: true,
            prompt: "<Execute> - this Digimon may attack".to_string(),
            effect_choices: None,
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mut plan_queue = VecDeque::from([PendingPlanStep::MaterialSet(vec![cid])]);
        let mut rows = Vec::new();
        let mut step_counter = 0;
        let mut encoded = 0;
        let mut expanded = 0;
        drain_plan_queue(
            &mut game,
            &[],
            0,
            &EntityMap::default(),
            &mut plan_queue,
            &mut rows,
            &mut step_counter,
            &mut encoded,
            &mut expanded,
        );
        // Stale MaterialSet must be dropped on SelectionKind::Target rather than executing the attack.
        assert!(rows.is_empty());
        assert!(plan_queue.is_empty());
        assert!(game.pending_selection.is_some());
    }

    #[test]
    fn optional_min2_multipick_select_budgeted_and_immediate_target_boundary() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let c0 = game.players[0].hand.remove(0);
        let cid0 = c0.card_id(&game.card_data).to_string();
        game.players[0]
            .battle_area
            .push(digimon_engine::permanent::Permanent::new(c0, 0));
        let act0 = encode_attack(0, 0);
        game.current_phase = GamePhase::SelectBudgeted;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::AnyField,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![act0, PASS],
            is_optional: true,
            prompt: "You may suspend 2 Digimon or Tamers".to_string(),
            effect_choices: None,
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        assert!(is_optional_min2_multipick(
            &game,
            game.pending_selection.as_ref().unwrap()
        ));

        let mask = build_action_mask(&game, 0);
        let mut rids = HashMap::new();
        rids.insert("perm-1".to_string(), cid0.clone());
        let opt_row = TraceRow::Intent(TraceIntentRow {
            seq: 1,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some(cid0.clone()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "BT26-050/ir-7-1".to_string(),
                response: AegisDecisionResponse::Optional { accept: true },
            },
        });
        let tgt_row = TraceRow::Intent(TraceIntentRow {
            seq: 2,
            seat: 0,
            memory_before: None,
            resolved_card_id: None,
            resolved_target_card_id: None,
            resolved_ids: rids,
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "tgt-2".to_string(),
                response: AegisDecisionResponse::ChooseTargets {
                    instance_ids: vec!["perm-1".to_string()],
                },
            },
        });
        // An intervening Optional separates the follow-up target (belongs to a new trigger),
        // so next_immediate_row_is_matching_target must return false, while a direct target returns true.
        assert!(!next_immediate_row_is_matching_target(
            &game,
            &mask,
            0,
            &[opt_row, tgt_row.clone()],
            &[false, false],
            0,
            &EntityMap::default(),
        ));
        assert!(next_immediate_row_is_matching_target(
            &game,
            &mask,
            0,
            &[tgt_row],
            &[false],
            0,
            &EntityMap::default(),
        ));
    }

    #[test]
    fn eff_play_rejected_on_field_and_trash_src_rejected_on_redirect() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let c0 = game.players[0].hand.remove(0);
        let cid0 = c0.card_id(&game.card_data).to_string();
        game.players[0]
            .battle_area
            .push(digimon_engine::permanent::Permanent::new(c0, 0));
        game.current_phase = GamePhase::SelectTarget;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::OwnField,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![100, PASS],
            is_optional: true,
            prompt: "Choose 1 of your Olympos XII Digimon".to_string(),
            effect_choices: None,
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let mask = build_action_mask(&game, 0);
        let mut rids = HashMap::new();
        rids.insert("s0-1".to_string(), cid0.clone());
        let play_row = TraceIntentRow {
            seq: 10,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some(cid0.clone()),
            resolved_target_card_id: None,
            resolved_ids: rids,
            from_zone: Some("hand".to_string()),
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "eff-play-10".to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec!["s0-1".to_string()],
                },
            },
        };
        let mut entities = EntityMap::default();
        entities.absorb(&play_row);
        assert!(resolve_intent_action(
            &game,
            &mask,
            0,
            &play_row,
            &entities,
            &mut VecDeque::new(),
        )
        .is_err());

        // trash-src-* must not answer an attack-redirect prompt.
        game.pending_selection.as_mut().unwrap().prompt =
            "Choose a new attack target among the opponent's unsuspended Digimon".to_string();
        let mut rids2 = HashMap::new();
        rids2.insert("perm-3".to_string(), cid0.clone());
        let trash_src_row = TraceIntentRow {
            seq: 11,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some(cid0),
            resolved_target_card_id: None,
            resolved_ids: rids2,
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "trash-src-11".to_string(),
                response: AegisDecisionResponse::ChooseTargets {
                    instance_ids: vec!["perm-3".to_string()],
                },
            },
        };
        entities.absorb(&trash_src_row);
        assert!(resolve_intent_action(
            &game,
            &mask,
            0,
            &trash_src_row,
            &entities,
            &mut VecDeque::new(),
        )
        .is_err());
        // Also reject `eff-play-*` on a `"Digivolve into ..."` Hand selection.
        let h_cid = game.players[0].hand[0].card_id(&game.card_data).to_string();
        let mut rids_h = HashMap::new();
        rids_h.insert("s0-h".to_string(), h_cid.clone());
        let play_hand_row = TraceIntentRow {
            seq: 12,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some(h_cid),
            resolved_target_card_id: None,
            resolved_ids: rids_h,
            from_zone: Some("hand".to_string()),
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "eff-play-12".to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec!["s0-h".to_string()],
                },
            },
        };
        entities.absorb(&play_hand_row);
        game.current_phase = GamePhase::SelectHand;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::Hand,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![0, PASS],
            is_optional: true,
            prompt: "Digivolve into a [DATA SQUAD] Digimon card in your hand".to_string(),
            effect_choices: None,
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Tamer,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: Some(0),
        });
        let h_mask = build_action_mask(&game, 0);
        assert!(resolve_intent_action(
            &game,
            &h_mask,
            0,
            &play_hand_row,
            &entities,
            &mut VecDeque::new(),
        )
        .is_err());
    }

    #[test]
    fn reveal_bucket_guards_rev_place_vs_rev_pick() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let c0 = game.players[0].hand.remove(0);
        let cid0 = c0.card_id(&game.card_data).to_string();
        game.revealed_cards.push(c0);
        game.current_phase = GamePhase::SelectReveal;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::RevealBucket {
                bucket_index: 0,
                min: 1,
                max: 1,
                picked: 0,
            },
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![SEL_REVEAL_START],
            is_optional: false,
            prompt: "Add 1 [Glowing Dawn] card to hand and place 1 under a [Glowing Dawn] Tamer"
                .to_string(),
            effect_choices: None,
            source_card: CardHandle(0),
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let mask = build_action_mask(&game, 0);
        let place_row = TraceIntentRow {
            seq: 51,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some(cid0.clone()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "rev-place-51".to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec![cid0.clone()],
                },
            },
        };
        let pick_row = TraceIntentRow {
            intent: AegisIntent::RespondDecision {
                decision_id: "rev-pick-50".to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec![cid0],
                },
            },
            ..place_row.clone()
        };
        assert!(resolve_intent_action(
            &game,
            &mask,
            0,
            &place_row,
            &EntityMap::default(),
            &mut VecDeque::new(),
        )
        .is_err());
        assert_eq!(
            resolve_intent_action(
                &game,
                &mask,
                0,
                &pick_row,
                &EntityMap::default(),
                &mut VecDeque::new(),
            ),
            Ok(SEL_REVEAL_START)
        );
    }

    #[test]
    fn matches_id_or_token_name_handles_token_suffix_in_card_name() {
        assert!(matches_id_or_token_name(
            "TOKEN-HINUKAMUY",
            "Hinukamuy Token",
            "TOKEN-Hinukamuy-Token"
        ));
        assert!(matches_id_or_token_name(
            "TOKEN-FAMILIAR",
            "Familiar",
            "TOKEN-Familiar-Token"
        ));
        assert!(!matches_id_or_token_name(
            "TOKEN-HINUKAMUY",
            "Hinukamuy Token",
            "TOKEN-Familiar-Token"
        ));
    }

    #[test]
    fn upcoming_row_accepts_replacement_prefix_and_first_order_trigger() {
        use digimon_engine::card_source::CardHandle;
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let synth_idx = game.player(0).hand[0].card_index;
        let synth_cid = game.player(0).hand[0].card_id(&game.card_data).to_string();
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::Replacement,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![59],
            is_optional: true,
            prompt: "May accept replacement: Replacement: when_would_leave_battle_area".to_string(),
            effect_choices: None,
            source_card: CardHandle(u16::MAX),
            source_permanent: None,
            source_kind: EffectSourceKind::Option,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            card_choice: None,
            zone_owner: None,
        });
        let repl_row = TraceRow::Intent(TraceIntentRow {
            seq: 91,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("EX12-070".to_string()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "replacement/675".to_string(),
                response: AegisDecisionResponse::Optional { accept: true },
            },
        });
        assert!(upcoming_row_accepts_replacement(
            &game,
            game.pending_selection.as_ref().unwrap(),
            &[repl_row],
            &[false],
            0,
            &EntityMap::default(),
            4,
        ));

        // For an OuterOptional Replacement, an OrderTriggers whose *second* entry names the
        // card (different batch after another card resolves first) must not block declining.
        game.pending_selection.as_mut().unwrap().source_card = CardHandle(synth_idx);
        game.pending_selection.as_mut().unwrap().prompt =
            format!("You may activate {synth_cid}'s triggered effect");
        let order_second_row = TraceRow::Intent(TraceIntentRow {
            seq: 162,
            seat: 0,
            memory_before: None,
            resolved_card_id: None,
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "order-161".to_string(),
                response: AegisDecisionResponse::OrderTriggers {
                    order: vec!["OTHER-001".to_string(), synth_cid],
                    optional_answers: HashMap::new(),
                },
            },
        });
        assert!(!upcoming_row_accepts_replacement(
            &game,
            game.pending_selection.as_ref().unwrap(),
            &[order_second_row],
            &[false],
            0,
            &EntityMap::default(),
            4,
        ));
    }

    #[test]
    fn consume_partition_source_plays_marks_digivolution_card_eff_plays() {
        let mk = |seq: u32, did: &str, fz: Option<&str>| {
            TraceRow::Intent(TraceIntentRow {
                seq,
                seat: 1,
                memory_before: None,
                resolved_card_id: Some("BT17-015".to_string()),
                resolved_target_card_id: None,
                resolved_ids: HashMap::new(),
                from_zone: fz.map(str::to_string),
                trashed_card_ids: None,
                paid_cost: None,
                trashed_security_seat: None,
                de_digivolve_count: None,
                intent: AegisIntent::RespondDecision {
                    decision_id: did.to_string(),
                    response: AegisDecisionResponse::SelectCards {
                        instance_ids: vec!["s1-1".to_string()],
                    },
                },
            })
        };
        let rows = vec![
            mk(99, "eff-play-99", Some("digivolutionCards")),
            mk(100, "eff-play-100", Some("digivolutionCards")),
            mk(101, "eff-play-101", Some("hand")),
        ];
        let mut consumed = vec![false; 3];
        consume_partition_source_plays(&rows, &mut consumed, 0, 1);
        assert_eq!(consumed, vec![true, true, false]);
    }

    #[test]
    fn order_triggers_rejects_all_mismatched_cards_on_optional_trigger_order() {
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let src_handle = game.player(0).hand[0].handle();
        let src_cid = game.player(0).hand[0].card_id(&game.card_data).to_string();

        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::TriggerOrder,
            selecting_player: 0,
            previous_phase: GamePhase::EndTurn,
            valid_action_ids: vec![30],
            is_optional: true,
            prompt: "Choose which triggered effect to resolve next (1 pending)".to_string(),
            effect_choices: Some(vec![EffectChoiceEntry {
                action_id: 30,
                label: format!("{src_cid} slot 2 (optional)"),
                source_card: Some(src_handle),
                source_kind: Some(EffectSourceKind::Tamer),
                timing: None,
                is_optional: true,
                keyword: None,
                count_choice: None,
                observation_metadata: Default::default(),
            }]),
            source_card: src_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Tamer,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            zone_owner: Some(0),
            card_choice: None,
        });
        let mask = build_action_mask(&game, 0);
        let entities = EntityMap::default();

        // Any matching entry in `order` (even second) is allowed.
        assert!(order_triggers_matches_optional_pending(
            &game,
            &mask,
            &["UNRELATED-999".to_string(), src_cid],
            &entities,
        ));
        // When ZERO entries in `order` match an optional TriggerOrder, reject so it is declined.
        assert!(!order_triggers_matches_optional_pending(
            &game,
            &mask,
            &["UNRELATED-998".to_string(), "UNRELATED-999".to_string()],
            &entities,
        ));
        assert!(!card_on_any_field(&game, "NONEXISTENT-999"));
    }

    #[test]
    fn rev_pick_rejects_modal_effect_choice_even_when_card_matches_source() {
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let src_handle = game.player(0).hand[0].handle();
        let src_cid = game.player(0).hand[0].card_id(&game.card_data).to_string();

        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "Add the picked card to your hand or place it as bottom digivolution card?"
                .to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    action_id: 30,
                    label: "Add to hand".to_string(),
                    source_card: Some(src_handle),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    action_id: 31,
                    label: "Place as bottom digivolution card".to_string(),
                    source_card: Some(src_handle),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: src_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            zone_owner: Some(0),
            card_choice: None,
        });
        let mask = build_action_mask(&game, 0);
        let row = TraceIntentRow {
            seq: 118,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some(src_cid.clone()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "rev-pick-118".to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec![src_cid],
                },
            },
        };
        assert!(resolve_intent_action(
            &game,
            &mask,
            0,
            &row,
            &EntityMap::default(),
            &mut VecDeque::new(),
        )
        .is_err());
    }

    #[test]
    fn pick_effect_choice_for_intent_routes_trash_src_to_trash_under_tamer() {
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let src_handle = game.player(0).hand[0].handle();
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31, 32],
            is_optional: false,
            prompt: "Will you pay the cost to play or use a [Glowing Dawn] card?".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    action_id: 30,
                    label: "Add your top security card to the hand".to_string(),
                    source_card: Some(src_handle),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    action_id: 31,
                    label: "Trash a bottom face-down card under a Tamer".to_string(),
                    source_card: Some(src_handle),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    action_id: 32,
                    label: "Don't pay the cost".to_string(),
                    source_card: Some(src_handle),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: src_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            zone_owner: Some(0),
            card_choice: None,
        });
        let mask = build_action_mask(&game, 0);
        let trash_src_row = TraceIntentRow {
            seq: 80,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("ST23-13".to_string()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "trash-src-80".to_string(),
                response: AegisDecisionResponse::ChooseTargets {
                    instance_ids: vec!["perm-9".to_string()],
                },
            },
        };
        let picked = pick_effect_choice_for_intent(
            &game,
            game.pending_selection.as_ref().unwrap(),
            &mask,
            &trash_src_row,
            &EntityMap::default(),
            &[],
            &[],
            0,
        );
        assert_eq!(picked, Some(31));
    }

    #[test]
    fn upcoming_row_matches_pending_detects_cross_seat_optional_accept_for_source_card() {
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let src_handle = game.player(1).hand[0].handle();
        let src_cid = game.player(1).hand[0].card_id(&game.card_data).to_string();
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 1,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "Place the top card of your deck face down under this Tamer?".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    action_id: 30,
                    label: "Place the top card of your deck face down under this Tamer".to_string(),
                    source_card: Some(src_handle),
                    source_kind: Some(EffectSourceKind::Tamer),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    action_id: 31,
                    label: "Don't place".to_string(),
                    source_card: Some(src_handle),
                    source_kind: Some(EffectSourceKind::Tamer),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: src_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Tamer,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            zone_owner: Some(1),
            card_choice: None,
        });
        let mask = build_action_mask(&game, 1);
        let opt_row = TraceRow::Intent(TraceIntentRow {
            seq: 36,
            seat: 1,
            memory_before: None,
            resolved_card_id: Some(src_cid),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "ST23-13/ir-6-0".to_string(),
                response: AegisDecisionResponse::Optional { accept: true },
            },
        });
        assert!(upcoming_row_matches_pending(
            &game,
            &mask,
            1,
            &[opt_row],
            &[false],
            0,
            &EntityMap::default(),
            4,
        ));
    }

    #[test]
    fn pre_action_choose_targets_binding_disambiguates_duplicate_permanents() {
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let card_a = game.player(1).hand[0].card_id(&game.card_data).to_string();
        // Put two copies of the same card on seat 1's battle area.
        let c0 = game.player_mut(1).hand.remove(0);
        let c1 = game
            .player(1)
            .hand
            .iter()
            .position(|c| c.card_id(&game.card_data) == card_a)
            .map(|idx| game.player_mut(1).hand.remove(idx))
            .unwrap_or_else(|| game.player_mut(1).deck.remove(0));
        let dup_cid = c1.card_id(&game.card_data).to_string();
        let c0_same = if c0.card_id(&game.card_data) == dup_cid {
            c0
        } else {
            game.player(1)
                .deck
                .iter()
                .position(|c| c.card_id(&game.card_data) == dup_cid)
                .map(|idx| game.player_mut(1).deck.remove(idx))
                .unwrap_or(c0)
        };
        let target_cid = c0_same.card_id(&game.card_data).to_string();
        let src_handle = c0_same.handle();
        game.player_mut(1)
            .battle_area
            .push(digimon_engine::permanent::Permanent::new(c0_same, 0));
        game.player_mut(1)
            .battle_area
            .push(digimon_engine::permanent::Permanent::new(c1, 0));
        if game.player(1).battle_area[0].top_card().card_id(&game.card_data)
            != game.player(1).battle_area[1].top_card().card_id(&game.card_data)
        {
            return;
        }
        game.current_phase = GamePhase::SelectTarget;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::OwnField,
            selecting_player: 1,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![100, 101],
            is_optional: false,
            prompt: "Place under 1 of your Tamers".to_string(),
            effect_choices: None,
            source_card: src_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Tamer,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            zone_owner: Some(1),
            card_choice: None,
        });
        let mut entities = EntityMap::default();
        let mut rids = HashMap::new();
        rids.insert("perm-2".to_string(), target_cid.clone());
        let bind_row = TraceIntentRow {
            seq: 20,
            seat: 1,
            memory_before: None,
            resolved_card_id: Some(target_cid.clone()),
            resolved_target_card_id: None,
            resolved_ids: rids,
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "place-tgt-20".to_string(),
                response: AegisDecisionResponse::ChooseTargets {
                    instance_ids: vec!["perm-2".to_string()],
                },
            },
        };
        entities.absorb(&bind_row);
        record_pre_action_permanent_binding(&game, &bind_row, 100, &mut entities);
        // Now querying a DIFFERENT permanentId ("perm-8") with the same card_id must skip slot 0.
        assert_eq!(
            find_field_slot_for_perm(&game, &entities, 1, "perm-8", &target_cid),
            Some(1)
        );
    }

    #[test]
    fn pick_effect_choice_uses_place_sec_from_zone_over_trashed_security_seat() {
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let src_handle = game.player(0).hand[0].handle();
        let src_cid = game.player(0).hand[0].card_id(&game.card_data).to_string();
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "Place a Digimon card as security from which area?".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    action_id: 30,
                    label: "From your hand".to_string(),
                    source_card: Some(src_handle),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    action_id: 31,
                    label: "From your Digimon's digivolution cards".to_string(),
                    source_card: Some(src_handle),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: src_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            zone_owner: Some(0),
            card_choice: None,
        });
        let mask = build_action_mask(&game, 0);
        let opt_row = TraceIntentRow {
            seq: 124,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some(src_cid),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: Some(0),
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "BT25-038/ir-7-0".to_string(),
                response: AegisDecisionResponse::Optional { accept: true },
            },
        };
        let place_sec_row = TraceRow::Intent(TraceIntentRow {
            seq: 125,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("BT25-034".to_string()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: Some("digivolutionCards".to_string()),
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "place-sec-125".to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec!["BT25-034".to_string()],
                },
            },
        });
        let picked = pick_effect_choice_for_intent(
            &game,
            game.pending_selection.as_ref().unwrap(),
            &mask,
            &opt_row,
            &EntityMap::default(),
            &[place_sec_row],
            &[false],
            0,
        );
        assert_eq!(picked, Some(31));
    }

    #[test]
    fn next_intent_is_choose_targets_matches_immediate_same_seat_target() {
        let tgt_row = TraceRow::Intent(TraceIntentRow {
            seq: 10,
            seat: 0,
            memory_before: None,
            resolved_card_id: None,
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "tgt-10".to_string(),
                response: AegisDecisionResponse::ChooseTargets {
                    instance_ids: vec!["perm-1".to_string()],
                },
            },
        });
        assert!(next_intent_is_choose_targets(&[tgt_row.clone()], &[false], 0, 0));
        assert!(!next_intent_is_choose_targets(&[tgt_row], &[false], 0, 1));
    }

    #[test]
    fn all_legal_candidates_have_no_sources_detects_noop_source_trash_prompt() {
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let c0 = game.player_mut(0).hand.remove(0);
        let c1 = game.player_mut(0).hand.remove(0);
        let src_handle = game.player(1).hand[0].handle();
        game.player_mut(0)
            .battle_area
            .push(digimon_engine::permanent::Permanent::new(c0, 0));
        game.player_mut(0)
            .battle_area
            .push(digimon_engine::permanent::Permanent::new(c1, 0));
        game.current_phase = GamePhase::SelectTarget;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::OppField,
            selecting_player: 1,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![100, 101],
            is_optional: false,
            prompt: "Trash the bottom 2 digivolution cards of 1 of your opponent's Digimon"
                .to_string(),
            effect_choices: None,
            source_card: src_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            zone_owner: Some(0),
            card_choice: None,
        });
        let mask = build_action_mask(&game, 1);
        assert!(all_legal_candidates_have_no_sources(
            &game,
            game.pending_selection.as_ref().unwrap(),
            &mask,
        ));
        // Once any legal candidate has a digivolution card, it is no longer a no-op.
        let extra = game.player_mut(0).hand.remove(0);
        game.player_mut(0).battle_area[1].card_sources.insert(0, extra);
        assert!(!all_legal_candidates_have_no_sources(
            &game,
            game.pending_selection.as_ref().unwrap(),
            &mask,
        ));
    }

    #[test]
    fn pick_effect_choice_selects_digivolution_card_branch_for_ret_src() {
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let src_handle = game.player(0).hand[0].handle();
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31, 32],
            is_optional: false,
            prompt: "Choose a card to return to the bottom of the deck".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    action_id: 30,
                    label: "Return another Digimon".to_string(),
                    source_card: Some(src_handle),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    action_id: 31,
                    label: "Return a digivolution card".to_string(),
                    source_card: Some(src_handle),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    action_id: 32,
                    label: "Do not return a card".to_string(),
                    source_card: Some(src_handle),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: src_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            zone_owner: Some(0),
            card_choice: None,
        });
        let mask = build_action_mask(&game, 0);
        let ret_src_row = TraceIntentRow {
            seq: 118,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some("EX13-061".to_string()),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: Some("digivolutionCards".to_string()),
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "ret-src-118".to_string(),
                response: AegisDecisionResponse::SelectCards {
                    instance_ids: vec!["EX13-061".to_string()],
                },
            },
        };
        let picked = pick_effect_choice_for_intent(
            &game,
            game.pending_selection.as_ref().unwrap(),
            &mask,
            &ret_src_row,
            &EntityMap::default(),
            &[],
            &[],
            0,
        );
        assert_eq!(picked, Some(31));
    }

    #[test]
    fn trigger_order_matches_inherited_source_by_host_top_card_and_keyword() {
        use digimon_engine::enums::{EffectSourceKind, Keyword};
        use digimon_engine::permanent::Permanent;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let inherited_card = game.player_mut(0).hand.remove(0);
        let mut top_card = game.player_mut(0).hand.remove(0);
        let mut other_card = game.player(0).hand[0].clone();
        let inh_cid = inherited_card.card_id(&game.card_data).to_string();
        let top_data_idx = game
            .card_data
            .iter()
            .position(|d| d.card_id != inh_cid)
            .expect("distinct card_id for top_card");
        top_card.data_index = top_data_idx;
        let top_cid = game.card_data[top_data_idx].card_id.clone();
        let other_data_idx = game
            .card_data
            .iter()
            .position(|d| d.card_id != inh_cid && d.card_id != top_cid)
            .expect("distinct card_id for other_card");
        other_card.data_index = other_data_idx;
        game.player_mut(0).hand[0].data_index = other_data_idx;

        let inherited_handle = inherited_card.handle();
        let other_handle = other_card.handle();
        let other_cid = game.card_data[other_data_idx].card_id.clone();
        assert_ne!(inh_cid, top_cid);
        assert_ne!(other_cid, top_cid);

        let mut perm = Permanent::new(inherited_card, 1);
        perm.card_sources.push(top_card);
        game.player_mut(0).battle_area.push(perm);

        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::TriggerOrder,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: true,
            prompt: "Choose which triggered effect to resolve next (2 pending)".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    action_id: 30,
                    label: format!("{other_cid} slot 1 (optional)"),
                    source_card: Some(other_handle),
                    source_kind: Some(EffectSourceKind::Option),
                    timing: None,
                    is_optional: true,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    action_id: 31,
                    label: "inherited Raid (optional)".to_string(),
                    source_card: Some(inherited_handle),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: true,
                    keyword: Some(Keyword::Raid),
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: other_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Option,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            zone_owner: Some(0),
            card_choice: None,
        });
        let mask = build_action_mask(&game, 0);
        let entities = EntityMap::default();

        // Optional TriggerOrder recognizes host top card matching an inherited source.
        assert!(order_triggers_matches_optional_pending(
            &game,
            &mask,
            &[top_cid.clone()],
            &entities,
        ));
        // match_trigger_choice picks the inherited Raid choice (31) over unrelated other_cid (30).
        let picked = match_trigger_choice(
            &game,
            &mask,
            &top_cid,
            Some(&top_cid),
            false,
            None,
            Some("raid"),
        )
        .expect("host top card should match inherited source trigger");
        assert_eq!(picked, 31);
    }

    #[test]
    fn keyword_optional_accept_matches_inherited_source_under_host_top_card() {
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::permanent::Permanent;
        use digimon_engine::selection::PendingSelection;

        let (_db, mut game) = setup_main_phase_game();
        let inherited_card = game.player_mut(0).hand.remove(0);
        let mut top_card = game.player_mut(0).hand.remove(0);
        let inh_cid = inherited_card.card_id(&game.card_data).to_string();
        let top_data_idx = game
            .card_data
            .iter()
            .position(|d| d.card_id != inh_cid)
            .expect("distinct card_id for top_card");
        top_card.data_index = top_data_idx;

        let inherited_handle = inherited_card.handle();
        let top_cid = game.card_data[top_data_idx].card_id.clone();
        assert_ne!(inh_cid, top_cid);

        let mut perm = Permanent::new(inherited_card, 1);
        perm.card_sources.push(top_card);
        game.player_mut(0).battle_area.push(perm);

        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::Replacement,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![59],
            is_optional: true,
            prompt: "You may activate inherited card's triggered effect".to_string(),
            effect_choices: None,
            source_card: inherited_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            zone_owner: Some(0),
            card_choice: None,
        });
        let mask = build_action_mask(&game, 0);
        let row = TraceIntentRow {
            seq: 62,
            seat: 0,
            memory_before: None,
            resolved_card_id: Some(top_cid),
            resolved_target_card_id: None,
            resolved_ids: HashMap::new(),
            from_zone: None,
            trashed_card_ids: None,
            paid_cost: None,
            trashed_security_seat: None,
            de_digivolve_count: None,
            intent: AegisIntent::RespondDecision {
                decision_id: "s0-host/keyword/Raid".to_string(),
                response: AegisDecisionResponse::Optional { accept: true },
            },
        };
        let mut pq = VecDeque::new();
        let act = resolve_intent_action(&game, &mask, 0, &row, &EntityMap::default(), &mut pq)
            .expect("/keyword/ Optional accept with host top card should match inherited source Replacement");
        assert_eq!(act, 59);
    }

    #[test]
    fn find_decline_effect_choice_recognizes_no_branch_on_yes_no_prompt() {
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let src_handle = game.player(0).hand[0].handle();
        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::EffectChoice,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: false,
            prompt: "Will you unsuspend this Digimon?".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    action_id: 30,
                    label: "Yes".to_string(),
                    source_card: Some(src_handle),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    action_id: 31,
                    label: "No".to_string(),
                    source_card: Some(src_handle),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: false,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: src_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            zone_owner: Some(0),
            card_choice: None,
        });
        let mask = build_action_mask(&game, 0);
        assert!(is_decline_choice_label("No"));
        assert!(!is_decline_choice_label("Yes"));
        assert!(!is_decline_choice_label("Place on bottom of deck"));
        assert_eq!(
            find_decline_effect_choice(game.pending_selection.as_ref().unwrap(), &mask),
            Some(31)
        );
    }

    #[test]
    fn order_triggers_reorders_when_trace_resolves_second_before_first() {
        use digimon_engine::enums::EffectSourceKind;
        use digimon_engine::selection::{EffectChoiceEntry, PendingSelection};

        let (_db, mut game) = setup_main_phase_game();
        let first_card = game.player(0).hand[0].clone();
        let first_cid = first_card.card_id(&game.card_data).to_string();
        let second_data_idx = game
            .card_data
            .iter()
            .position(|d| d.card_id != first_cid)
            .expect("distinct card_id");
        game.player_mut(0).hand[1].data_index = second_data_idx;
        let second_cid = game.card_data[second_data_idx].card_id.clone();
        let first_handle = game.player(0).hand[0].handle();
        let second_handle = game.player(0).hand[1].handle();

        game.current_phase = GamePhase::EffectChoice;
        game.pending_selection = Some(PendingSelection {
            kind: SelectionKind::TriggerOrder,
            selecting_player: 0,
            previous_phase: GamePhase::Main,
            valid_action_ids: vec![30, 31],
            is_optional: true,
            prompt: "Choose which triggered effect to resolve next (2 pending)".to_string(),
            effect_choices: Some(vec![
                EffectChoiceEntry {
                    action_id: 30,
                    label: format!("{first_cid} slot 0 (optional)"),
                    source_card: Some(first_handle),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: true,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
                EffectChoiceEntry {
                    action_id: 31,
                    label: format!("{second_cid} slot 1 (optional)"),
                    source_card: Some(second_handle),
                    source_kind: Some(EffectSourceKind::Digimon),
                    timing: None,
                    is_optional: true,
                    keyword: None,
                    count_choice: None,
                    observation_metadata: Default::default(),
                },
            ]),
            source_card: first_handle,
            source_permanent: None,
            source_kind: EffectSourceKind::Digimon,
            callback: Box::new(|_, _| {}),
            on_decline: None,
            zone_owner: Some(0),
            card_choice: None,
        });
        let mask = build_action_mask(&game, 0);
        let mk_opt = |seq: u32, cid: &str| {
            TraceRow::Intent(TraceIntentRow {
                seq,
                seat: 0,
                memory_before: None,
                resolved_card_id: Some(cid.to_string()),
                resolved_target_card_id: None,
                resolved_ids: HashMap::new(),
                from_zone: None,
                trashed_card_ids: None,
                paid_cost: None,
                trashed_security_seat: None,
                de_digivolve_count: None,
                intent: AegisIntent::RespondDecision {
                    decision_id: format!("opt-{seq}"),
                    response: AegisDecisionResponse::Optional { accept: true },
                },
            })
        };
        let order = vec![first_cid.clone(), second_cid.clone()];
        let entities = EntityMap::default();

        // Case 1: second_cid resolved immediately AND first_cid accepted later -> pick 31 first, queue first_cid.
        let trace_reordered = vec![mk_opt(1, &second_cid), mk_opt(2, &first_cid)];
        let mut pq = VecDeque::new();
        let act = resolve_order_triggers_with_lookahead(
            &game,
            &mask,
            0,
            &order,
            &HashMap::new(),
            &entities,
            &trace_reordered,
            &[false, false],
            0,
            &mut pq,
        )
        .expect("should reorder to second_cid");
        assert_eq!(act, 31);
        assert_eq!(pq.len(), 1);

        // Case 2: second_cid follows, first_cid NEVER appears later (was declined/auto-resolved) -> keep order[0] (30).
        let trace_declined_first = vec![mk_opt(1, &second_cid)];
        let mut pq2 = VecDeque::new();
        let act2 = resolve_order_triggers_with_lookahead(
            &game,
            &mask,
            0,
            &order,
            &HashMap::new(),
            &entities,
            &trace_declined_first,
            &[false],
            0,
            &mut pq2,
        )
        .expect("should keep order[0] when first_cid never appears later");
        assert_eq!(act2, 30);
    }
}
