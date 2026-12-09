// Native desktop game API.
//
// Gameplay is now routed directly through Tauri `invoke()` to the in-process
// engine. There is no hosted gameplay fallback in this module.
//
// The engine DTO carries less detail than the full frontend `GameState`
// (no DP breakdowns, keyword metadata, source lists, etc.). The translator
// below fills the richer frontend shape with safe defaults so the store and
// components render without errors; unmodeled affordances (keyword chips,
// DP tooltips) will appear empty until the engine surfaces them.

import { invoke } from '@tauri-apps/api/core';
import { httpJson, isInTauriRuntime, isWasmRuntime } from './engineRuntime';
import {
  callWasmWorker,
  useWasmAiTelemetryStore,
  wasmCreateGame,
} from '@/wasm/wasmEngineClient';
import type { AiTelemetry } from '@/wasm/wasmEngineWorker';
import type {
  ActionTrace,
  DecodedAction,
  GameEvent,
  GameState,
  PermanentInfo,
  PlayerState,
  TensorSummary,
} from '@/types/game';
import { GamePhase } from '@/types/game';
import type { CardChoiceToken } from '@/types/cardChoice';
import type {
  CardDto,
  GameStateDto,
  PermanentDto,
  PlayerDto,
} from './engineDtos';
import { normalizeGameEvents } from '@/utils/gameEvents';

// ─── Engine response envelopes ────────────────────────────────────────

interface CreateGameCommandResponse {
  game_id: string;
  seed: string;
  state: GameStateDto;
  action_mask: number[];
  agent_pending: boolean;
}

interface ActionCommandResponse {
  state: GameStateDto;
  action_mask: number[];
  is_game_over: boolean;
  logs: string[];
  events: GameEvent[];
  action_context: Record<string, unknown>;
  action_traces?: ActionTraceDto[];
  agent_pending?: boolean;
}

interface StepCommandResponse {
  state: GameStateDto;
  action_mask: number[];
  logs: string[];
  events: GameEvent[];
  is_human_turn: boolean;
  is_game_over: boolean;
  action_traces?: ActionTraceDto[];
  agent_pending?: boolean;
}

interface SurrenderCommandResponse {
  state: GameStateDto;
  action_mask: number[];
  logs: string[];
  events: GameEvent[];
  is_game_over: boolean;
  surrendered_by: number;
}

interface DecodedActionDto {
  action_id: number;
  player_id: number;
  phase: string;
  kind: DecodedAction['kind'];
  label: string;
  source_zone: DecodedAction['sourceZone'];
  source_index: number | null;
  target_zone: DecodedAction['targetZone'];
  target_index: number | null;
  card_id: string | null;
  card_name: string | null;
  effect_name: string | null;
}

interface TensorSummaryDto {
  player_id: number;
  profile_id: string;
  profile_version: number;
  tensor_size: number;
  mask_size: number;
  legal_action_count: number;
  card_id_slot_count: number;
  scalar_slot_count: number;
  turn_count: number;
  phase: string;
  memory: number;
  tensor_head: number[];
}

interface ActionTraceDto {
  actor: string;
  player_id: number;
  action_id: number;
  decoded: DecodedActionDto;
  tensor_summary?: TensorSummaryDto | null;
}

// ─── Frontend-facing response shapes ─────────────────────────────────

export type PlayerKind = 'human' | 'greedy' | 'trained';

interface CreateGameParams {
  deck1?: string[];
  deck2?: string[];
  deck1_raw?: string;
  deck2_raw?: string;
  player1_type?: string;
  player2_type?: string;
  player1_policy?: string;
  player2_policy?: string;
  player1_model?: string | null;
  player2_model?: string | null;
  agent_action_delay_ms?: number;
  player_kinds?: PlayerKind[];
  player_model_ids?: (string | null)[];
  seed?: string | null;
  /** Paced agent stepping (add-bot-action-pacing): cap agent autoplay at
   *  one action per request so each bot action renders as a beat. Only
   *  meaningful on the browser wire's create (which runs an opening agent
   *  prelude); the desktop create runs no prelude. */
  paced?: boolean;
}

interface CreateGameResponse {
  game_id: string;
  seed?: string;
  state: GameState;
  action_mask: number[];
  logs?: string[];
  events?: GameEvent[];
  recording_metadata?: Record<string, unknown>;
  player_labels?: Record<number, string>;
  /** True when an agent action remains after a paced create's prelude
   *  (browser wire only — desktop create runs no prelude). */
  agent_pending?: boolean;
}

const MAX_U64 = 18_446_744_073_709_551_615n;

export function normalizeSeedInput(seed: string | null | undefined): string | null {
  const trimmed = seed?.trim() ?? '';
  if (!trimmed) return null;
  if (!/^\d+$/.test(trimmed)) {
    throw new Error('Seed must be a base-10 integer in the u64 range.');
  }
  const parsed = BigInt(trimmed);
  if (parsed > MAX_U64) {
    throw new Error('Seed must be in the u64 range.');
  }
  return parsed.toString();
}

interface ActionResponse {
  state: GameState;
  action_mask: number[];
  is_game_over: boolean;
  seed?: string;
  logs?: string[];
  events?: GameEvent[];
  action_context?: Record<string, unknown>;
  action_traces?: ActionTrace[];
  /** True while a non-human agent still has actions to take (paced mode).
   *  The pacing driver should call `stepGame(gameId, { paced: true })`. */
  agent_pending?: boolean;
}

interface StepResponse {
  state: GameState;
  action_mask: number[];
  seed?: string;
  logs: string[];
  events?: GameEvent[];
  is_human_turn: boolean;
  is_game_over: boolean;
  action_traces?: ActionTrace[];
  /** See ActionResponse.agent_pending. */
  agent_pending?: boolean;
}

interface SurrenderResponse {
  state: GameState;
  action_mask: number[];
  seed?: string;
  logs: string[];
  events?: GameEvent[];
  is_game_over: boolean;
  surrendered_by: number;
}

// ─── DTO → frontend state translation ────────────────────────────────

// Maps the engine phase string to the frontend `GamePhase` enum. The engine's
// string set is a superset (e.g. `Start`/`End` are split into `Unsuspend`/
// `Draw`/`EndTurn`); we map everything sensible and fall through to `Main`
// so the UI keeps rendering.
function mapPhase(phaseStr: string): GamePhase {
  switch (phaseStr) {
    case 'Mulligan':
      return GamePhase.Mulligan;
    case 'Unsuspend':
    case 'Draw':
      return GamePhase.Draw;
    case 'Breeding':
      return GamePhase.Breeding;
    case 'Main':
      return GamePhase.Main;
    case 'EndTurn':
    case 'EndOfTurnAction':
      return GamePhase.EndOfTurnAction;
    case 'SelectTarget':
      return GamePhase.SelectTarget;
    case 'SelectMaterial':
      return GamePhase.SelectMaterial;
    case 'SelectTrash':
      return GamePhase.SelectTrash;
    case 'SelectSource':
      return GamePhase.SelectSource;
    case 'SelectHand':
      return GamePhase.SelectHand;
    case 'SelectReveal':
      return GamePhase.SelectReveal;
    case 'SelectSecurity':
      return GamePhase.SelectSecurity;
    case 'EffectChoice':
      return GamePhase.SelectEffectChoice;
    case 'BlockTiming':
      return GamePhase.BlockTiming;
    case 'CounterTiming':
      return GamePhase.CounterTiming;
    case 'AllianceTiming':
      return GamePhase.AllianceTiming;
    case 'SelectPermutation':
      return GamePhase.SelectPermutation;
    case 'SelectUnion':
      return GamePhase.SelectUnion;
    case 'SelectBudgeted':
      return GamePhase.SelectBudgeted;
    case 'SelectBreedingPermanent':
      return GamePhase.SelectBreedingPermanent;
    case 'SelectPlayOrder':
      return GamePhase.SelectPlayOrder;
    default:
      return GamePhase.Main;
  }
}

const CARD_KIND_INDEX: Record<CardDto['card_kind'], number> = {
  Digimon: 0,
  Tamer: 1,
  Option: 2,
  DigiEgg: 3,
  Dual: 2,
};

function mapCardKind(cardKind: CardDto['card_kind'] | string): number {
  return CARD_KIND_INDEX[cardKind as CardDto['card_kind']] ?? 2;
}

const COLOR_INDEX: Record<string, number> = {
  Red: 0,
  Blue: 1,
  Yellow: 2,
  Green: 3,
  Black: 4,
  Purple: 5,
  White: 6,
};

function mapColors(colors: string[]): number[] {
  return colors.map((c) => COLOR_INDEX[c] ?? -1).filter((i) => i >= 0);
}

function toPermanentInfo(perm: PermanentDto): PermanentInfo {
  const top = perm.top_card;
  const mainEffectText = perm.main_effect_text ?? '';
  return {
    topCardId: top.card_id,
    topCardName: top.card_name,
    dp: perm.effective_dp ?? 0,
    level: top.level,
    isSuspended: perm.is_suspended,
    // Digivolution cards only — the top card is not a digivolution card, so
    // a 3-card stack has 2 sources. Mirrors the browser wire's `sourceCount`
    // (`serialization.rs` emits `stack_size - 1`).
    sourceCount: Math.max(0, perm.stack_size - 1),
    keywords: perm.keywords ?? [],
    keywordBreakdown: perm.keyword_breakdown ?? { innate: [], gained: [] },
    securityAttackModifier: perm.security_attack_modifier ?? 0,
    linkedCardIds: perm.linked_card_ids ?? [],
    sources: [
      {
        cardId: top.card_id,
        cardName: top.card_name,
        isTop: true,
        optState: 0,
        dpContribution: perm.effective_dp ?? 0,
        mainEffectText,
        inheritedEffectText: '',
        colors: mapColors(top.colors),
      },
      // Non-top digivolution sources (bottom→top). Kept after the top so the
      // source picker can `filter(!isTop)` and index by engine source_index.
      ...(perm.sources ?? []).map((s) => ({
        cardId: s.card_id,
        cardName: s.card_name,
        isTop: false,
        optState: 0,
        dpContribution: 0,
        mainEffectText: s.main_effect_text ?? '',
        inheritedEffectText: s.inherited_effect_text ?? '',
        colors: mapColors(s.colors),
      })),
    ],
    mainEffectText,
    inheritedEffects: (perm.inherited_effects ?? []).map((e) => ({
      sourceIndex: e.source_index,
      cardId: e.card_id,
      cardName: e.card_name,
      text: e.text,
    })),
    linkEffects: (perm.link_effects ?? []).map((e) => ({
      linkIndex: e.link_index,
      cardId: e.card_id,
      cardName: e.card_name,
      text: e.text,
    })),
    modifiers: (perm.modifiers ?? []).map((m) => ({
      type: m.type,
      value: m.value,
      expiry: m.expiry,
      sourceCardId: m.source_card_id,
    })),
    dpBreakdown: {
      base: perm.dp_breakdown?.base ?? top.dp,
      sources: [],
      temporary: perm.dp_breakdown?.temporary ?? 0,
      total: perm.dp_breakdown?.total ?? (perm.effective_dp ?? top.dp),
    },
    turnPlayed: perm.turn_played,
    colors: mapColors(top.colors),
  };
}

function toPlayerState(player: PlayerDto, memory: number): PlayerState {
  const battleArea = player.battle_area.map(toPermanentInfo);
  return {
    id: player.id,
    memory,
    handCount: player.hand.length,
    handIds: player.hand.map((c) => c.card_id),
    handCards: player.hand.map((c) => ({
      cardId: c.card_id,
      cardName: c.card_name,
      playCost: c.play_cost,
      level: c.level,
      dp: c.dp,
      colors: mapColors(c.colors),
      cardKind: mapCardKind(c.card_kind),
      evoCosts:
        c.evo_costs?.map((e) => ({
          color: e.color,
          level: e.level,
          cost: e.cost,
        })) ?? [],
    })),
    securityCount: player.security_count,
    securityIds: [],
    deckCount: player.deck_count,
    eggDeckCount: player.egg_deck_count ?? 0,
    battleAreaCount: battleArea.length,
    battleArea,
    breedingArea: player.breeding ? toPermanentInfo(player.breeding) : null,
    // Trash is a public zone — render its cards (top-of-pile last). Falls back
    // to the count via an empty list on older engine builds without `trash`.
    trashIds: (player.trash ?? []).map((c) => c.card_id),
  };
}

export function dtoToGameState(dto: GameStateDto): GameState {
  const player1: PlayerDto | undefined =
    dto.players.find((p) => p.id === 0) ?? dto.players[0];
  if (!player1) {
    throw new Error('Engine returned a game state with no players');
  }
  const player2: PlayerDto =
    dto.players.find((p) => p.id === 1) ?? dto.players[1] ?? player1;
  const memory0 = dto.turn_player === 0 ? dto.memory : -dto.memory;
  return {
    turnCount: dto.turn_count,
    currentPhase: mapPhase(dto.current_phase),
    currentPlayer: dto.turn_player,
    // Raw engine seat (0/1), same convention as currentPlayer. 0 = the local
    // human (player1), so the mulligan UI shows "you go first" when this is 0.
    firstPlayer: dto.first_player,
    // Engine `memory` is from the TURN PLAYER's perspective; the UI contract
    // (MemoryGauge, and the browser wire's `to_ui_json` memoryGauge) is
    // player-1's perspective. Without this flip, the opponent's memory
    // renders on the local player's side of the gauge during the
    // opponent's turn — visible since paced bot turns exposed mid-turn
    // states (add-bot-action-pacing).
    memoryGauge: memory0,
    isGameOver: dto.game_over,
    // Convert the engine's raw player id (0/1) to the UI's 1-indexed
    // convention (1/2), matching `localPlayer={1}` + `playerLabels{1,2}` in
    // ResultOverlay/PhaseIndicator and the `selectingPlayer + 1` mapping below.
    // Without this, the local human (engine 0) winning shows "Defeat".
    winner: dto.winner == null ? null : dto.winner + 1,
    player1: toPlayerState(player1, memory0),
    player2: toPlayerState(player2, -memory0),
    revealedCards: (dto.revealed_cards ?? []).map((rc) => ({
      cardId: rc.card_id,
      owner: rc.owner,
    })),
    pendingSelection: dto.pending_selection
      ? {
          phase: mapPhase(dto.pending_selection.phase),
          cardChoice: dto.pending_selection.card_choice,
          validIndices: dto.pending_selection.valid_action_ids,
          isOptional: dto.pending_selection.is_optional,
          prompt: dto.pending_selection.prompt,
          // Engine is 0-based (player_id 0/1); frontend convention is
          // 1-based (1 = "you", 2 = "opponent"), and PromptBar's
          // `localPlayer` is hardcoded to 1. Without this +1, every
          // engine-0 pending selection would render as "Waiting for
          // opponent…" when it's actually the user's turn.
          selectingPlayer: dto.pending_selection.selecting_player + 1,
          // Field selections encode own- and opponent-field targets in the
          // SAME id range (`OWN_FIELD_START + slot`); `kind` is the only
          // signal of which side. Drop it and "delete an opponent's Digimon"
          // prompts become unclickable. See `utils/selectionTargets.ts`.
          kind: dto.pending_selection.kind,
          // Same 0-based -> 1-based shift as selectingPlayer. Hand/Trash
          // selections can index the OPPONENT's zone (EX11-012 Medusamon);
          // SelectionPanel picks the card list by this.
          zoneOwner:
            dto.pending_selection.zone_owner == null
              ? undefined
              : dto.pending_selection.zone_owner + 1,
          // EffectChoice branches need to thread through with their actual
          // engine `action_id`s; the frontend's broken `EFFECT_CHOICE_START`
          // range scan can't find them otherwise.
          effectChoices: dto.pending_selection.effect_choices?.map((c) => ({
            index: c.index,
            // Real source card when the engine resolved one (renders the
            // card face in the chooser); synthetic id otherwise so the
            // entry still keys/renders as a placeholder.
            cardId: c.card_id ?? `effect-${c.index}`,
            cardName: c.card_name ?? c.label,
            label: c.label,
            // Pass engine action_id through so SelectionPanel can dispatch
            // it directly without recomputing from index.
            actionId: c.action_id,
            countChoice: c.count_choice,
          })),
        }
      : null,
    pendingAttack: null,
  };
}

export function toTensorSummary(summary: TensorSummaryDto): TensorSummary {
  return {
    playerId: summary.player_id,
    profileId: summary.profile_id,
    profileVersion: summary.profile_version,
    tensorSize: summary.tensor_size,
    maskSize: summary.mask_size,
    legalActionCount: summary.legal_action_count,
    cardIdSlotCount: summary.card_id_slot_count,
    scalarSlotCount: summary.scalar_slot_count,
    turnCount: summary.turn_count,
    phase: summary.phase,
    memory: summary.memory,
    tensorHead: summary.tensor_head,
  };
}

export function toDecodedAction(action: DecodedActionDto): DecodedAction {
  return {
    actionId: action.action_id,
    playerId: action.player_id,
    phase: action.phase,
    kind: action.kind,
    label: action.label,
    sourceZone: action.source_zone,
    sourceIndex: action.source_index,
    targetZone: action.target_zone,
    targetIndex: action.target_index,
    cardId: action.card_id,
    cardName: action.card_name,
    effectName: action.effect_name ?? null,
  };
}

export function toActionTrace(trace: ActionTraceDto): ActionTrace {
  return {
    actor: trace.actor,
    playerId: trace.player_id,
    actionId: trace.action_id,
    decoded: toDecodedAction(trace.decoded),
    tensorSummary: trace.tensor_summary
      ? toTensorSummary(trace.tensor_summary)
      : null,
  };
}

export function toActionTraces(
  traces: ActionTraceDto[] | undefined,
): ActionTrace[] | undefined {
  return traces?.map(toActionTrace);
}

// ─── Commands (mirror gameApi.ts exports) ─────────────────────────────

export async function createGame(
  params: CreateGameParams,
): Promise<CreateGameResponse> {
  if (isWasmRuntime()) {
    const kinds = params.player_kinds ?? deriveKinds(params) ?? ['human', 'greedy'];
    const modelIds: [string | null, string | null] = [
      params.player_model_ids?.[0] ?? params.player1_model ?? null,
      params.player_model_ids?.[1] ?? params.player2_model ?? null,
    ];
    const p1Kind = kinds[0] ?? 'human';
    const p2Kind = kinds[1] ?? 'greedy';
    const resp = await wasmCreateGame({
      deck1: params.deck1 ?? [],
      deck2: params.deck2 ?? [],
      playerKinds: [p1Kind, p2Kind],
      playerModelIds: modelIds,
      seed: normalizeSeedInput(params.seed),
      paced: params.paced ?? false,
    });
    return {
      game_id: resp.game_id,
      seed: resp.seed,
      state: resp.state as GameState,
      action_mask: resp.action_mask,
      logs: resp.logs ?? [],
      events: normalizeGameEvents(resp.events as GameEvent[]),
      player_labels: resp.player_labels,
      agent_pending: resp.agent_pending,
    };
  }

  // Browser-dev path: hit the FastAPI `/games` endpoint. The Rust
  // engine's `to_ui_json()` already returns the camelCase `GameState`
  // shape so no DTO translation is needed; the response slots directly
  // into the store.
  if (!isInTauriRuntime()) {
    const kinds = params.player_kinds ?? deriveKinds(params);
    const modelIds = params.player_model_ids ?? [
      params.player1_model ?? null,
      params.player2_model ?? null,
    ];
    const p1Kind = kinds ? kinds[0] : 'greedy';
    const p2Kind = kinds ? kinds[1] : 'greedy';
    const body = {
      deck1: params.deck1 ?? [],
      deck2: params.deck2 ?? [],
      deck1_raw: params.deck1_raw,
      deck2_raw: params.deck2_raw,
      player1_type: p1Kind === 'human' ? 'human' : 'agent',
      player2_type: p2Kind === 'human' ? 'human' : 'agent',
      player1_policy: p1Kind === 'trained' ? 'trained' : 'greedy',
      player2_policy: p2Kind === 'trained' ? 'trained' : 'greedy',
      player1_model: p1Kind === 'trained' ? modelIds[0] : null,
      player2_model: p2Kind === 'trained' ? modelIds[1] : null,
      paced: params.paced ?? false,
      seed: normalizeSeedInput(params.seed),
    };
    const httpResp = await httpJson<{
      game_id: string;
      state: GameState;
      action_mask: number[];
      logs?: string[];
      events?: GameEvent[];
      player_labels?: Record<number, string>;
      agent_pending?: boolean;
      seed?: string;
    }>('/games', { method: 'POST', body });
    return {
      game_id: httpResp.game_id,
      seed: httpResp.seed,
      state: httpResp.state,
      action_mask: httpResp.action_mask,
      logs: httpResp.logs ?? [],
      events: normalizeGameEvents(httpResp.events),
      player_labels: httpResp.player_labels,
      agent_pending: httpResp.agent_pending,
    };
  }

  // Desktop path: Tauri invoke into the in-process Rust engine.
  // Engine accepts optional `player_kinds` / `player_model_ids`.
  // If the caller passed those directly, forward verbatim. Otherwise fall
  // back to deriving them from the legacy string-typed fields so existing
  // call sites work without modification.
  const kinds = params.player_kinds ?? deriveKinds(params);
  const modelIds = params.player_model_ids ?? [null, null];
  const resp = await invoke<CreateGameCommandResponse>('rust_create_game', {
    deck1: params.deck1 ?? null,
    deck2: params.deck2 ?? null,
    playerKinds: kinds ?? null,
    playerModelIds: modelIds,
    seed: normalizeSeedInput(params.seed),
  });
  return {
    game_id: resp.game_id,
    seed: resp.seed,
    state: dtoToGameState(resp.state),
    action_mask: resp.action_mask,
    logs: [],
    events: [],
    // Without this the frontend defaulted agent_pending to false, so when the
    // AI goes first (e.g. it mulligans first while the human goes second) the
    // human's controls weren't locked and the paced driver didn't advance the
    // AI — the human had to click their mulligan twice.
    agent_pending: resp.agent_pending,
  };
}

export async function createVsAgentGame(params: {
  modelId: string;
  userDeck: { main_deck: string[]; egg_deck: string[] };
  opponentDeck: { main_deck: string[]; egg_deck: string[] };
}): Promise<{ game_id: string }> {
  const resp = await createGame({
    deck1: [...params.userDeck.egg_deck, ...params.userDeck.main_deck],
    deck2: [...params.opponentDeck.egg_deck, ...params.opponentDeck.main_deck],
    player_kinds: ['human', 'trained'],
    player_model_ids: [null, params.modelId],
  });
  return { game_id: resp.game_id };
}

function deriveKinds(params: CreateGameParams): PlayerKind[] | null {
  if (!params.player1_type && !params.player2_type) return null;
  return [
    toKind(params.player1_type, params.player1_policy),
    toKind(params.player2_type, params.player2_policy),
  ];
}

function toKind(type: string | undefined, policy: string | undefined): PlayerKind {
  if (type === 'human' || !type) return 'human';
  if (policy === 'trained') return 'trained';
  return 'greedy';
}

export async function sendAction(
  gameId: string,
  action: number,
  opts?: { paced?: boolean; expectedCardChoice?: CardChoiceToken },
): Promise<ActionResponse> {
  const paced = opts?.paced ?? false;
  if (isWasmRuntime()) {
    const telemetryStore = useWasmAiTelemetryStore.getState();
    if (!paced) telemetryStore.setThinking(true);
    try {
      const wasmResp = await callWasmWorker<{
        state: GameState;
        action_mask: number[];
        is_game_over: boolean;
        logs: string[];
        events: GameEvent[];
        action_context?: Record<string, unknown>;
        action_traces?: ActionTraceDto[];
        agent_pending?: boolean;
        seed?: string;
        ai_telemetry?: AiTelemetry;
      }>('game_send_action', { action, paced });
      telemetryStore.recordTelemetry(wasmResp.ai_telemetry);
      return {
        state: wasmResp.state,
        action_mask: wasmResp.action_mask,
        is_game_over: wasmResp.is_game_over,
        seed: wasmResp.seed,
        logs: wasmResp.logs ?? [],
        events: normalizeGameEvents(wasmResp.events),
        action_context: wasmResp.action_context,
        action_traces: toActionTraces(wasmResp.action_traces),
        agent_pending: wasmResp.agent_pending,
      };
    } finally {
      if (!paced) telemetryStore.setThinking(false);
    }
  }
  if (!isInTauriRuntime()) {
    const httpResp = await httpJson<{
      state: GameState;
      action_mask: number[];
      is_game_over: boolean;
      logs: string[];
      events: GameEvent[];
      action_context?: Record<string, unknown>;
      agent_pending?: boolean;
      seed?: string;
    }>(`/games/${gameId}/actions`, { method: 'POST', body: {
      action, paced, expected_card_choice: opts?.expectedCardChoice,
    } });
    return {
      state: httpResp.state,
      action_mask: httpResp.action_mask,
      is_game_over: httpResp.is_game_over,
      seed: httpResp.seed,
      logs: httpResp.logs,
      events: normalizeGameEvents(httpResp.events),
      action_context: httpResp.action_context,
      // Browser-dev path doesn't currently surface action_traces — those
      // are produced by the Tauri command's per-step `explain_action`
      // call. Acceptable trade-off; the ticker stays empty in browser
      // mode but the game itself works.
      action_traces: [],
      agent_pending: httpResp.agent_pending,
    };
  }
  const resp = await invoke<ActionCommandResponse>('rust_submit_action', {
    action,
    paced,
    expectedCardChoice: opts?.expectedCardChoice,
  });
  return {
    state: dtoToGameState(resp.state),
    action_mask: resp.action_mask,
    is_game_over: resp.is_game_over,
    logs: resp.logs,
    events: normalizeGameEvents(resp.events),
    action_context: resp.action_context,
    action_traces: toActionTraces(resp.action_traces),
    agent_pending: resp.agent_pending,
  };
}

export async function stepGame(
  gameId: string,
  opts?: { paced?: boolean },
): Promise<StepResponse> {
  const paced = opts?.paced ?? false;
  if (isWasmRuntime()) {
    const telemetryStore = useWasmAiTelemetryStore.getState();
    telemetryStore.setThinking(true);
    try {
      const wasmResp = await callWasmWorker<{
        state: GameState;
        action_mask: number[];
        is_game_over: boolean;
        logs: string[];
        events: GameEvent[];
        is_human_turn: boolean;
        action_traces?: ActionTraceDto[];
        agent_pending?: boolean;
        seed?: string;
        ai_telemetry?: AiTelemetry;
      }>('game_step', { paced });
      telemetryStore.recordTelemetry(wasmResp.ai_telemetry);
      return {
        state: wasmResp.state,
        action_mask: wasmResp.action_mask,
        seed: wasmResp.seed,
        logs: wasmResp.logs ?? [],
        events: normalizeGameEvents(wasmResp.events),
        is_human_turn: wasmResp.is_human_turn,
        is_game_over: wasmResp.is_game_over,
        action_traces: toActionTraces(wasmResp.action_traces),
        agent_pending: wasmResp.agent_pending,
      };
    } finally {
      telemetryStore.setThinking(false);
    }
  }
  if (!isInTauriRuntime()) {
    // Paced beats go through the dedicated one-action route; unpaced keeps
    // the legacy drain-to-human `/steps`.
    const route = paced ? `/games/${gameId}/agent-step` : `/games/${gameId}/steps`;
    const httpResp = await httpJson<{
      state: GameState;
      action_mask: number[];
      is_game_over: boolean;
      logs: string[];
      events: GameEvent[];
      is_human_turn: boolean;
      agent_pending?: boolean;
      seed?: string;
    }>(route, { method: 'POST' });
    return {
      state: httpResp.state,
      action_mask: httpResp.action_mask,
      seed: httpResp.seed,
      logs: httpResp.logs,
      events: normalizeGameEvents(httpResp.events),
      is_human_turn: httpResp.is_human_turn,
      is_game_over: httpResp.is_game_over,
      action_traces: [],
      agent_pending: httpResp.agent_pending,
    };
  }
  const resp = await invoke<StepCommandResponse>('rust_step_game', { paced });
  return {
    state: dtoToGameState(resp.state),
    action_mask: resp.action_mask,
    logs: resp.logs,
    events: normalizeGameEvents(resp.events),
    is_human_turn: resp.is_human_turn,
    is_game_over: resp.is_game_over,
    action_traces: toActionTraces(resp.action_traces),
    agent_pending: resp.agent_pending,
  };
}

export async function getBoardTensorSummary(
  _gameId: string,
  playerId: number,
): Promise<TensorSummary> {
  const summary = await invoke<TensorSummaryDto | null>(
    'rust_get_board_tensor_summary',
    { playerId },
  );
  if (!summary) {
    throw new Error('Engine returned no board tensor summary');
  }
  return toTensorSummary(summary);
}

export async function getState(gameId: string): Promise<GameState> {
  if (isWasmRuntime()) {
    return callWasmWorker<GameState>('game_state');
  }
  if (!isInTauriRuntime()) {
    // Browser-dev path: FastAPI returns the camelCase `to_ui_json()`
    // shape directly (already a `GameState` payload), no DTO mapping.
    return httpJson<GameState>(`/games/${gameId}/state`);
  }
  const dto = await invoke<GameStateDto>('get_rust_game_state');
  return dtoToGameState(dto);
}

export async function getMask(gameId: string): Promise<number[]> {
  if (isWasmRuntime()) {
    return callWasmWorker<number[]>('game_action_mask');
  }
  if (!isInTauriRuntime()) {
    // FastAPI wraps the mask in `{ action_mask }`; the Tauri path returns
    // the bare array. Unwrap so callers see one shape regardless of runtime.
    const resp = await httpJson<{ action_mask: number[] }>(
      `/games/${gameId}/action-mask`,
    );
    return resp.action_mask;
  }
  return invoke<number[]>('rust_get_mask');
}

/**
 * Decoded list of every currently-legal action for the current decision
 * player, each carrying source-card and effect identity. The action bar
 * renders activatable effects from this instead of re-deriving action
 * semantics from raw mask bit-ranges (which mis-decodes trash/hand [Main]
 * effects). Parallel to {@link getMask}: dedicated call on both wires.
 */
export async function getDecodedActions(
  gameId: string,
): Promise<DecodedAction[]> {
  if (isWasmRuntime()) {
    const dtos = await callWasmWorker<DecodedActionDto[]>('game_decoded_actions');
    return dtos.map(toDecodedAction);
  }
  if (!isInTauriRuntime()) {
    const resp = await httpJson<{ decoded_actions: DecodedActionDto[] }>(
      `/games/${gameId}/decoded-actions`,
    );
    return resp.decoded_actions.map(toDecodedAction);
  }
  const dtos = await invoke<DecodedActionDto[]>('rust_get_decoded_actions');
  return dtos.map(toDecodedAction);
}

export async function getLog(_gameId: string): Promise<string[]> {
  if (isWasmRuntime()) {
    return [];
  }
  if (!isInTauriRuntime()) {
    // No dedicated log endpoint in the browser-dev FastAPI surface — the
    // per-step logs flow through action/step responses instead. Returning
    // an empty buffer is the closest correct behavior.
    return [];
  }
  return invoke<string[]>('rust_get_log');
}

export async function surrenderGame(
  gameId: string,
  playerId: number,
): Promise<SurrenderResponse> {
  if (isWasmRuntime()) {
    const wasmResp = await callWasmWorker<{
      state: GameState;
      action_mask: number[];
      logs: string[];
      events: GameEvent[];
      is_game_over: boolean;
      surrendered_by: number;
      seed?: string;
    }>('game_surrender', { player_id: playerId });
    return {
      state: wasmResp.state,
      action_mask: wasmResp.action_mask,
      seed: wasmResp.seed,
      logs: wasmResp.logs ?? [],
      events: normalizeGameEvents(wasmResp.events),
      is_game_over: wasmResp.is_game_over,
      surrendered_by: wasmResp.surrendered_by,
    };
  }
  if (!isInTauriRuntime()) {
    const httpResp = await httpJson<{
      state: GameState;
      action_mask: number[];
      logs: string[];
      events: GameEvent[];
      is_game_over: boolean;
      surrendered_by: number;
      seed?: string;
    }>(`/games/${gameId}/surrender`, {
      method: 'POST',
      body: { player_id: playerId },
    });
    return {
      state: httpResp.state,
      action_mask: httpResp.action_mask,
      seed: httpResp.seed,
      logs: httpResp.logs,
      events: normalizeGameEvents(httpResp.events),
      is_game_over: httpResp.is_game_over,
      surrendered_by: httpResp.surrendered_by,
    };
  }
  const resp = await invoke<SurrenderCommandResponse>('rust_surrender', {
    playerId,
  });
  return {
    state: dtoToGameState(resp.state),
    action_mask: resp.action_mask,
    logs: resp.logs,
    events: normalizeGameEvents(resp.events),
    is_game_over: resp.is_game_over,
    surrendered_by: resp.surrendered_by,
  };
}

/**
 * Roll the session back by one human action. Supported in both browser-dev
 * (FastAPI) and Split-WASM (replays seed/decks minus last human action and
 * resets AI recurrent state). Intentionally a no-op in Tauri desktop runtime.
 */
export async function undoGame(gameId: string): Promise<StepResponse | null> {
  if (isWasmRuntime()) {
    const wasmResp = await callWasmWorker<{
      state: GameState;
      action_mask: number[];
      is_game_over: boolean;
      logs: string[];
      events: GameEvent[];
      is_human_turn: boolean;
      seed?: string;
    }>('game_undo');
    return {
      state: wasmResp.state,
      action_mask: wasmResp.action_mask,
      seed: wasmResp.seed,
      logs: wasmResp.logs ?? [],
      events: normalizeGameEvents(wasmResp.events),
      is_human_turn: wasmResp.is_human_turn,
      is_game_over: wasmResp.is_game_over,
      action_traces: [],
    };
  }
  if (!isInTauriRuntime()) {
    const httpResp = await httpJson<{
      state: GameState;
      action_mask: number[];
      is_game_over: boolean;
      logs: string[];
      events: GameEvent[];
      is_human_turn: boolean;
    }>(`/games/${gameId}/undo`, { method: 'POST' });
    return {
      state: httpResp.state,
      action_mask: httpResp.action_mask,
      logs: httpResp.logs,
      events: normalizeGameEvents(httpResp.events),
      is_human_turn: httpResp.is_human_turn,
      is_game_over: httpResp.is_game_over,
      action_traces: [],
    };
  }
  return null;
}

export async function deleteGame(gameId: string): Promise<void> {
  if (isWasmRuntime()) {
    useWasmAiTelemetryStore.getState().reset();
    await callWasmWorker('game_delete');
    return;
  }
  if (!isInTauriRuntime()) {
    await httpJson<{ status: string }>(`/games/${gameId}`, { method: 'DELETE' });
    return;
  }
  await invoke('rust_delete_game');
}
