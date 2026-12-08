/**
 * Client for the stateless private ONNX inference microservice
 * (`code/digimon-infer-server`).
 *
 * The browser runs the full Rust rules engine in WebAssembly (`digimon-engine-wasm`),
 * computes the observation tensor + legal action mask locally, and sends ONLY
 * `(model_id, obs_b64, action_mask_b64, hidden_state_token)` over HTTPS.
 * Model weights never leave the server.
 */

export type PrivateModelArch = 'mlp' | 'lstm' | 'entity_lstm';

export interface PrivateModelInfo {
  id: string;
  name: string;
  model_type: PrivateModelArch;
  has_value_head: boolean;
  observation_profile: string;
  tensor_version: number;
  feature_schema_version: string;
  tensor_layout_hash: string;
  tensor_size: number;
  action_space_size: number;
  action_schema_version: number;
  num_layers: number;
  hidden_size: number;
  deck_name: string | null;
  archetype: string | null;
  starter_deck: string | null;
  deck_cards?: string[] | null;
  notes: string | null;
}

export interface InferHealth {
  status: string;
  models_loaded: number;
  action_space_size: number;
  action_schema_version: number;
}

export interface TopActionProb {
  action_id: number;
  prob: number;
}

export interface InferResponse {
  model_id: string;
  action_id: number;
  value?: number;
  hidden_state_token?: string;
  top_actions?: TopActionProb[];
  inference_ms: number;
}

export interface InferRequestParams {
  modelId: string;
  obs: Float32Array;
  actionMask: Float32Array | Uint8Array | number[];
  hiddenStateToken?: string | null;
  topK?: number;
  baseUrl?: string;
  apiKey?: string | null;
}

const INFER_URL_STORAGE_KEY = 'digimon.wasm.inferApiUrl';

export function getInferApiUrl(): string {
  try {
    if (typeof localStorage !== 'undefined') {
      const override = localStorage.getItem(INFER_URL_STORAGE_KEY)?.trim();
      if (override) return override.replace(/\/+$/, '');
    }
  } catch {
    // Worker or restricted storage context — fall through to env default.
  }
  const envUrl = (import.meta.env.VITE_INFER_API_URL as string | undefined)?.trim();
  if (envUrl) return envUrl.replace(/\/+$/, '');
  return 'http://localhost:8080';
}

export function setInferApiUrl(url: string | null): void {
  if (typeof localStorage === 'undefined') return;
  const cleaned = url?.trim().replace(/\/+$/, '') ?? '';
  if (!cleaned) {
    localStorage.removeItem(INFER_URL_STORAGE_KEY);
  } else {
    localStorage.setItem(INFER_URL_STORAGE_KEY, cleaned);
  }
}

export function getInferApiKey(): string | null {
  const envKey = (import.meta.env.VITE_INFER_API_KEY as string | undefined)?.trim();
  return envKey || null;
}

/**
 * Encode a `Float32Array` as little-endian standard base64 bytes.
 * Keeps wire payloads ~3x smaller than JSON float arrays and avoids JSON
 * number-parsing overhead on the inference server.
 */
export function encodeFloat32Base64(arr: Float32Array): string {
  const bytes = new Uint8Array(arr.buffer, arr.byteOffset, arr.byteLength);
  return bytesToBase64(bytes);
}

/**
 * Encode an action mask as a compact 1-byte-per-action (0/1) base64 buffer
 * (2,192 raw bytes instead of 8,768 f32 bytes).
 */
export function encodeMaskU8Base64(mask: Float32Array | Uint8Array | number[]): string {
  const out = new Uint8Array(mask.length);
  for (let i = 0; i < mask.length; i += 1) {
    out[i] = (mask[i] ?? 0) >= 0.5 ? 1 : 0;
  }
  return bytesToBase64(out);
}

function bytesToBase64(bytes: Uint8Array): string {
  // Chunked `String.fromCharCode` prevents call-stack overflow on 38 KB tensors.
  const CHUNK = 0x8000;
  const parts: string[] = [];
  for (let i = 0; i < bytes.length; i += CHUNK) {
    const slice = bytes.subarray(i, Math.min(i + CHUNK, bytes.length));
    parts.push(String.fromCharCode(...slice));
  }
  return btoa(parts.join(''));
}

export async function fetchInferHealth(baseUrl?: string): Promise<InferHealth> {
  const root = (baseUrl ?? getInferApiUrl()).replace(/\/+$/, '');
  const resp = await fetch(`${root}/health`);
  if (!resp.ok) {
    throw new Error(`Inference server health check failed: HTTP ${resp.status}`);
  }
  return (await resp.json()) as InferHealth;
}

export async function fetchPrivateModels(baseUrl?: string): Promise<PrivateModelInfo[]> {
  const root = (baseUrl ?? getInferApiUrl()).replace(/\/+$/, '');
  const resp = await fetch(`${root}/v1/models`);
  if (!resp.ok) {
    throw new Error(`Failed to fetch hosted models: HTTP ${resp.status}`);
  }
  const payload = (await resp.json()) as { models?: PrivateModelInfo[] };
  return payload.models ?? [];
}

export async function requestPrivateInference(
  params: InferRequestParams,
): Promise<InferResponse> {
  const root = (params.baseUrl ?? getInferApiUrl()).replace(/\/+$/, '');
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
  };
  const apiKey = params.apiKey !== undefined ? params.apiKey : getInferApiKey();
  if (apiKey) {
    headers.Authorization = `Bearer ${apiKey}`;
  }

  const body: Record<string, unknown> = {
    model_id: params.modelId,
    obs_b64: encodeFloat32Base64(params.obs),
    action_mask_b64: encodeMaskU8Base64(params.actionMask),
  };
  if (params.hiddenStateToken) {
    body.hidden_state_token = params.hiddenStateToken;
  }
  if (params.topK && params.topK > 0) {
    body.top_k = params.topK;
  }

  const resp = await fetch(`${root}/v1/infer`, {
    method: 'POST',
    headers,
    body: JSON.stringify(body),
  });
  if (!resp.ok) {
    let detail = `HTTP ${resp.status}`;
    try {
      const err = (await resp.json()) as { error?: string };
      if (err.error) detail = err.error;
    } catch {
      // ignore non-JSON error bodies
    }
    throw new Error(`Private inference failed: ${detail}`);
  }
  return (await resp.json()) as InferResponse;
}
