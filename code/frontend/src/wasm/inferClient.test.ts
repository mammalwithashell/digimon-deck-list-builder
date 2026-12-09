import { describe, expect, it, vi, afterEach } from 'vitest';
import {
  encodeFloat32Base64,
  encodeMaskU8Base64,
  requestPrivateInference,
} from './inferClient';

afterEach(() => {
  vi.restoreAllMocks();
});

describe('inferClient wire encoding', () => {
  it('encodes Float32Array as exact little-endian base64 bytes', () => {
    const input = new Float32Array([0, 1.5, -2.25, 42]);
    const b64 = encodeFloat32Base64(input);
    const decoded = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    expect(decoded.byteLength).toBe(16);
    const view = new DataView(decoded.buffer);
    expect(view.getFloat32(0, true)).toBeCloseTo(0);
    expect(view.getFloat32(4, true)).toBeCloseTo(1.5);
    expect(view.getFloat32(8, true)).toBeCloseTo(-2.25);
    expect(view.getFloat32(12, true)).toBeCloseTo(42);
  });

  it('encodes action masks compactly as 1 byte per action', () => {
    const mask = new Float32Array([0, 1, 0.2, 0.9, 1]);
    const b64 = encodeMaskU8Base64(mask);
    const decoded = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    expect(Array.from(decoded)).toEqual([0, 1, 0, 1, 1]);
  });

  it('threads opaque hidden_state_token to /v1/infer', async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      json: async () => ({
        model_id: 'entity-v3',
        action_id: 62,
        value: 0.42,
        hidden_state_token: 'next-sealed-token',
        inference_ms: 4.5,
      }),
    });
    vi.stubGlobal('fetch', fetchMock);

    const res = await requestPrivateInference({
      modelId: 'entity-v3',
      obs: new Float32Array([1, 2, 3]),
      actionMask: new Float32Array([0, 1]),
      hiddenStateToken: 'prev-sealed-token',
      baseUrl: 'https://infer.example.com',
    });

    expect(res.action_id).toBe(62);
    expect(res.hidden_state_token).toBe('next-sealed-token');
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(url).toBe('https://infer.example.com/v1/infer');
    const body = JSON.parse(init.body as string) as Record<string, unknown>;
    expect(body.model_id).toBe('entity-v3');
    expect(body.hidden_state_token).toBe('prev-sealed-token');
    expect(typeof body.obs_b64).toBe('string');
    expect(typeof body.action_mask_b64).toBe('string');
  });
});
