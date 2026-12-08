/**
 * Dedicated Web Worker hosting the Rust `digimon-engine-wasm` module.
 *
 * Keeping the WASM engine in a Worker guarantees:
 * 1. One-time parsing of embedded `cards.json` / `cards.pack` never stalls UI paint.
 * 2. All rules resolution, masking, deck validation, and observation tensor
 *    computation run off the main thread at 0 server compute cost.
 * 3. For `trained` AI seats, the Worker computes `(obs, action_mask)` locally
 *    and calls the private `/v1/infer` microservice, threading each seat's
 *    opaque encrypted `hidden_state_token` across turns.
 */

/// <reference lib="webworker" />

import {
  requestPrivateInference,
  type PrivateModelInfo,
} from './inferClient';

type WasmModule = typeof import('./pkg/digimon_engine_wasm');
type WasmGameInstance = InstanceType<WasmModule['WasmGame']>;

export type SeatKind = 'human' | 'greedy' | 'trained';

export interface AiTelemetry {
  modelId: string;
  modelName: string;
  modelType: string;
  inferenceMs: number;
  value?: number;
}

interface WorkerRequest {
  id: number;
  op: string;
  payload?: Record<string, unknown>;
}

interface WorkerResponse {
  id: number;
  ok: boolean;
  data?: unknown;
  error?: string;
}

let wasmModPromise: Promise<WasmModule> | null = null;
let activeGame: WasmGameInstance | null = null;
let activeGameId = '';
let seatKinds: [SeatKind, SeatKind] = ['human', 'greedy'];
let seatModels: [PrivateModelInfo | null, PrivateModelInfo | null] = [null, null];
let seatHiddenTokens: [string | null, string | null] = [null, null];
let inferBaseUrl = 'http://localhost:8080';
let inferApiKey: string | null = null;

async function loadWasm(): Promise<WasmModule> {
  if (!wasmModPromise) {
    wasmModPromise = (async () => {
      const mod = await import('./pkg/digimon_engine_wasm');
      await mod.default();
      return mod;
    })();
  }
  return wasmModPromise;
}

function parseJson<T>(raw: string): T {
  return JSON.parse(raw) as T;
}

function isHumanSeat(playerId1Based: number): boolean {
  const idx = playerId1Based === 1 ? 0 : 1;
  return seatKinds[idx] === 'human';
}

async function pickAgentAction(
  game: WasmGameInstance,
  playerId1Based: number,
): Promise<{ actionId: number; actorLabel: string; telemetry?: AiTelemetry }> {
  const idx = playerId1Based === 1 ? 0 : 1;
  const kind = seatKinds[idx];
  const model = seatModels[idx];

  if (kind === 'trained' && model) {
    const obs = game.observation_tensor(model.observation_profile);
    const mask = game.action_mask();
    const infer = await requestPrivateInference({
      modelId: model.id,
      obs,
      actionMask: mask,
      hiddenStateToken: seatHiddenTokens[idx],
      topK: 3,
      baseUrl: inferBaseUrl,
      apiKey: inferApiKey,
    });
    if (infer.hidden_state_token) {
      seatHiddenTokens[idx] = infer.hidden_state_token;
    }
    return {
      actionId: infer.action_id,
      actorLabel: model.name,
      telemetry: {
        modelId: model.id,
        modelName: model.name,
        modelType: model.model_type,
        inferenceMs: infer.inference_ms,
        value: infer.value,
      },
    };
  }

  return {
    actionId: game.greedy_action(),
    actorLabel: 'Greedy Bot',
  };
}

interface RawStepEnvelope {
  seed: string;
  state: Record<string, unknown>;
  action_mask: number[];
  is_game_over: boolean;
  is_human_turn: boolean;
  logs: string[];
  events: unknown[];
  action_context: Record<string, unknown>;
  action_traces: unknown[];
}

async function runAgentSteps(
  game: WasmGameInstance,
  paced: boolean,
): Promise<RawStepEnvelope & { agent_pending: boolean; ai_telemetry?: AiTelemetry }> {
  const maxSteps = paced ? 1 : 256;
  const allEvents: unknown[] = [];
  const allLogs: string[] = [];
  const allTraces: unknown[] = [];
  let lastEnv: RawStepEnvelope | null = null;
  let lastTelemetry: AiTelemetry | undefined;

  for (let i = 0; i < maxSteps; i += 1) {
    if (game.is_game_over() || game.is_human_turn()) break;
    const pid = game.current_player_id();
    const { actionId, actorLabel, telemetry } = await pickAgentAction(game, pid);
    if (telemetry) lastTelemetry = telemetry;
    const stepRaw = game.step_action(actionId, actorLabel);
    lastEnv = parseJson<RawStepEnvelope>(stepRaw);
    allEvents.push(...lastEnv.events);
    allLogs.push(...lastEnv.logs);
    allTraces.push(...lastEnv.action_traces);
  }

  if (!lastEnv) {
    const state = parseJson<Record<string, unknown>>(game.state_json());
    const mask = Array.from(game.action_mask(), (v) => (v > 0.5 ? 1 : 0));
    lastEnv = {
      seed: game.seed_str(),
      state,
      action_mask: mask,
      is_game_over: game.is_game_over(),
      is_human_turn: game.is_human_turn(),
      logs: [],
      events: [],
      action_context: {},
      action_traces: [],
    };
  } else {
    lastEnv.events = allEvents;
    lastEnv.logs = allLogs;
    lastEnv.action_traces = allTraces;
  }

  const agentPending = !game.is_game_over() && !game.is_human_turn();
  return {
    ...lastEnv,
    agent_pending: agentPending,
    ai_telemetry: lastTelemetry,
  };
}

async function handleOp(op: string, payload: Record<string, unknown> = {}): Promise<unknown> {
  const wasm = await loadWasm();

  switch (op) {
    case 'configure': {
      if (typeof payload.inferBaseUrl === 'string' && payload.inferBaseUrl.trim()) {
        inferBaseUrl = payload.inferBaseUrl.trim().replace(/\/+$/, '');
      }
      if (typeof payload.inferApiKey === 'string') {
        inferApiKey = payload.inferApiKey.trim() || null;
      } else if (payload.inferApiKey === null) {
        inferApiKey = null;
      }
      return { ok: true };
    }

    case 'contracts':
      return parseJson(wasm.wasm_engine_contracts());

    case 'deck_parse':
      return parseJson(wasm.wasm_parse_deck(String(payload.deck ?? '')));

    case 'deck_validate':
      return parseJson(
        wasm.wasm_validate_deck(
          JSON.stringify(payload.main_deck ?? []),
          JSON.stringify(payload.egg_deck ?? []),
          String(payload.game_mode ?? 'standard'),
        ),
      );

    case 'deck_tested_cards':
      return parseJson(wasm.wasm_list_tested_cards());

    case 'deck_card_database':
      return parseJson(wasm.wasm_card_database());

    case 'deck_formats':
      return parseJson(wasm.wasm_list_formats());

    case 'deck_card_legality':
      return parseJson(
        wasm.wasm_card_legality(
          String(payload.card_id ?? ''),
          String(payload.game_mode ?? 'standard'),
        ),
      );

    case 'deck_card_legality_bulk':
      return parseJson(
        wasm.wasm_card_legality_bulk(String(payload.game_mode ?? 'standard')),
      );

    case 'game_create': {
      if (typeof payload.inferBaseUrl === 'string' && payload.inferBaseUrl.trim()) {
        inferBaseUrl = payload.inferBaseUrl.trim().replace(/\/+$/, '');
      }
      if (activeGame) {
        activeGame.free();
        activeGame = null;
      }
      const deck1 = (payload.deck1 as string[]) ?? [];
      const deck2 = (payload.deck2 as string[]) ?? [];
      const kinds = (payload.player_kinds as [SeatKind, SeatKind] | undefined) ?? [
        'human',
        'greedy',
      ];
      const models = (payload.player_models as [PrivateModelInfo | null, PrivateModelInfo | null] | undefined) ?? [
        null,
        null,
      ];
      const seed = (payload.seed as string | null | undefined) ?? undefined;
      const paced = Boolean(payload.paced);

      seatKinds = [kinds[0] ?? 'human', kinds[1] ?? 'greedy'];
      seatModels = [models[0] ?? null, models[1] ?? null];
      seatHiddenTokens = [null, null];

      const game = new wasm.WasmGame(
        JSON.stringify(deck1),
        JSON.stringify(deck2),
        seed,
        seatKinds[0] === 'human',
        seatKinds[1] === 'human',
      );
      activeGame = game;
      activeGameId = `wasm-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`;

      const playerLabels: Record<number, string> = {
        1: seatKinds[0] === 'human' ? 'You' : (seatModels[0]?.name ?? 'Greedy Bot'),
        2: seatKinds[1] === 'human' ? 'Player 2' : (seatModels[1]?.name ?? 'Greedy Bot'),
      };

      // If AI acts first (e.g. mulligan) and caller asked for non-paced startup,
      // drain opening bot turns; for paced startup leave `agent_pending` true so
      // `usePacedAgentDriver` animates each beat smoothly.
      if (!paced && !game.is_human_turn() && !game.is_game_over()) {
        const res = await runAgentSteps(game, false);
        return {
          game_id: activeGameId,
          seed: res.seed,
          state: res.state,
          action_mask: res.action_mask,
          logs: res.logs,
          events: res.events,
          player_labels: playerLabels,
          agent_pending: res.agent_pending,
          ai_telemetry: res.ai_telemetry,
        };
      }

      const state = parseJson<Record<string, unknown>>(game.state_json());
      const mask = Array.from(game.action_mask(), (v) => (v > 0.5 ? 1 : 0));
      return {
        game_id: activeGameId,
        seed: game.seed_str(),
        state,
        action_mask: mask,
        logs: [],
        events: [],
        player_labels: playerLabels,
        agent_pending: !game.is_game_over() && !game.is_human_turn(),
      };
    }

    case 'game_state': {
      if (!activeGame) throw new Error('No active WASM game');
      return parseJson(activeGame.state_json());
    }

    case 'game_action_mask': {
      if (!activeGame) throw new Error('No active WASM game');
      return Array.from(activeGame.action_mask(), (v) => (v > 0.5 ? 1 : 0));
    }

    case 'game_decoded_actions': {
      if (!activeGame) throw new Error('No active WASM game');
      return parseJson(activeGame.legal_actions_json());
    }

    case 'game_send_action': {
      if (!activeGame) throw new Error('No active WASM game');
      const action = Number(payload.action);
      const paced = Boolean(payload.paced);
      const pid = activeGame.current_player_id();
      const actor = isHumanSeat(pid) ? 'Human' : 'Agent';
      const humanEnv = parseJson<RawStepEnvelope>(activeGame.step_action(action, actor));

      if (!paced && !activeGame.is_game_over() && !activeGame.is_human_turn()) {
        const botEnv = await runAgentSteps(activeGame, false);
        return {
          ...botEnv,
          events: [...humanEnv.events, ...botEnv.events],
          logs: [...humanEnv.logs, ...botEnv.logs],
          action_traces: [...humanEnv.action_traces, ...botEnv.action_traces],
        };
      }

      return {
        ...humanEnv,
        agent_pending: !activeGame.is_game_over() && !activeGame.is_human_turn(),
      };
    }

    case 'game_step': {
      if (!activeGame) throw new Error('No active WASM game');
      const paced = Boolean(payload.paced);
      return runAgentSteps(activeGame, paced);
    }

    case 'game_surrender': {
      if (!activeGame) throw new Error('No active WASM game');
      const playerId = Number(payload.player_id ?? 1);
      return parseJson(activeGame.surrender(playerId));
    }

    case 'game_undo': {
      if (!activeGame) throw new Error('No active WASM game');
      const res = parseJson<RawStepEnvelope & { reset_ai_state?: boolean }>(
        activeGame.undo_last_human_action(),
      );
      if (res.reset_ai_state) {
        seatHiddenTokens = [null, null];
      }
      return {
        ...res,
        action_traces: [],
        agent_pending: !activeGame.is_game_over() && !activeGame.is_human_turn(),
      };
    }

    case 'game_delete': {
      if (activeGame) {
        activeGame.free();
        activeGame = null;
      }
      activeGameId = '';
      seatHiddenTokens = [null, null];
      return { status: 'deleted' };
    }

    default:
      throw new Error(`Unknown WASM worker op: ${op}`);
  }
}

self.onmessage = async (event: MessageEvent<WorkerRequest>) => {
  const { id, op, payload } = event.data;
  try {
    const data = await handleOp(op, payload);
    const reply: WorkerResponse = { id, ok: true, data };
    self.postMessage(reply);
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    const reply: WorkerResponse = { id, ok: false, error: message };
    self.postMessage(reply);
  }
};
