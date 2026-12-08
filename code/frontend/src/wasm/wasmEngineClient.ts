/**
 * Main-thread Promise RPC client for `wasmEngineWorker.ts`.
 *
 * Also tracks live AI inference telemetry (model name, inference latency,
 * optional value estimate, thinking state) so the Arena HUD can display a
 * subtle Aegis-style status indicator while the private inference server
 * evaluates a turn.
 */

import { create } from 'zustand';
import { getInferApiKey, getInferApiUrl, type PrivateModelInfo } from './inferClient';
import type { AiTelemetry, SeatKind } from './wasmEngineWorker';

interface PendingCall {
  resolve: (data: unknown) => void;
  reject: (err: Error) => void;
}

interface WorkerResponse {
  id: number;
  ok: boolean;
  data?: unknown;
  error?: string;
}

export interface WasmAiTelemetryState {
  isThinking: boolean;
  activeModel: PrivateModelInfo | null;
  lastTelemetry: AiTelemetry | null;
  setThinking: (thinking: boolean) => void;
  setActiveModel: (model: PrivateModelInfo | null) => void;
  recordTelemetry: (telemetry: AiTelemetry | null | undefined) => void;
  reset: () => void;
}

export const useWasmAiTelemetryStore = create<WasmAiTelemetryState>((set) => ({
  isThinking: false,
  activeModel: null,
  lastTelemetry: null,
  setThinking: (isThinking) => set({ isThinking }),
  setActiveModel: (activeModel) => set({ activeModel }),
  recordTelemetry: (telemetry) => {
    if (telemetry) set({ lastTelemetry: telemetry });
  },
  reset: () => set({ isThinking: false, activeModel: null, lastTelemetry: null }),
}));

let worker: Worker | null = null;
let nextId = 1;
const pending = new Map<number, PendingCall>();
let cachedModels = new Map<string, PrivateModelInfo>();

export function registerPrivateModels(models: PrivateModelInfo[]): void {
  cachedModels = new Map(models.map((m) => [m.id, m]));
}

export function getRegisteredPrivateModel(id: string | null | undefined): PrivateModelInfo | null {
  if (!id) return null;
  return cachedModels.get(id) ?? null;
}

function ensureWorker(): Worker {
  if (!worker) {
    worker = new Worker(new URL('./wasmEngineWorker.ts', import.meta.url), {
      type: 'module',
    });
    worker.onmessage = (event: MessageEvent<WorkerResponse>) => {
      const { id, ok, data, error } = event.data;
      const entry = pending.get(id);
      if (!entry) return;
      pending.delete(id);
      if (ok) {
        entry.resolve(data);
      } else {
        entry.reject(new Error(error ?? 'WASM worker request failed'));
      }
    };
    worker.onerror = (event) => {
      const err = new Error(event.message || 'WASM engine worker crashed');
      for (const entry of pending.values()) {
        entry.reject(err);
      }
      pending.clear();
      worker?.terminate();
      worker = null;
    };
    // Push runtime infer server configuration immediately.
    void callWasmWorker('configure', {
      inferBaseUrl: getInferApiUrl(),
      inferApiKey: getInferApiKey(),
    }).catch(() => {
      /* handled on next call */
    });
  }
  return worker;
}

export function callWasmWorker<T>(
  op: string,
  payload?: Record<string, unknown>,
): Promise<T> {
  const w = ensureWorker();
  const id = nextId++;
  return new Promise<T>((resolve, reject) => {
    pending.set(id, {
      resolve: (data) => resolve(data as T),
      reject,
    });
    w.postMessage({ id, op, payload });
  });
}

export async function syncInferConfig(): Promise<void> {
  if (!worker) return;
  await callWasmWorker('configure', {
    inferBaseUrl: getInferApiUrl(),
    inferApiKey: getInferApiKey(),
  });
}

export async function wasmCreateGame(params: {
  deck1: string[];
  deck2: string[];
  playerKinds: [SeatKind, SeatKind];
  playerModelIds: [string | null, string | null];
  seed?: string | null;
  paced?: boolean;
}): Promise<{
  game_id: string;
  seed: string;
  state: unknown;
  action_mask: number[];
  logs: string[];
  events: unknown[];
  player_labels: Record<number, string>;
  agent_pending: boolean;
  ai_telemetry?: AiTelemetry;
}> {
  const m1 = getRegisteredPrivateModel(params.playerModelIds[0]);
  const m2 = getRegisteredPrivateModel(params.playerModelIds[1]);
  const telemetryStore = useWasmAiTelemetryStore.getState();
  telemetryStore.reset();
  telemetryStore.setActiveModel(m2 ?? m1);

  const res = await callWasmWorker<{
    game_id: string;
    seed: string;
    state: unknown;
    action_mask: number[];
    logs: string[];
    events: unknown[];
    player_labels: Record<number, string>;
    agent_pending: boolean;
    ai_telemetry?: AiTelemetry;
  }>('game_create', {
    deck1: params.deck1,
    deck2: params.deck2,
    player_kinds: params.playerKinds,
    player_models: [m1, m2],
    seed: params.seed ?? null,
    paced: params.paced ?? false,
    inferBaseUrl: getInferApiUrl(),
  });
  telemetryStore.recordTelemetry(res.ai_telemetry);
  return res;
}
