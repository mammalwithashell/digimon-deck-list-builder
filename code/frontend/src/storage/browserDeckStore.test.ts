import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@/wasm/wasmEngineClient', () => ({
  callWasmWorker: vi.fn().mockResolvedValue({
    is_valid: true,
    errors: [],
    warnings: [],
  }),
}));

import * as browserDeckStore from './browserDeckStore';

beforeEach(() => {
  localStorage.clear();
});

describe('browserDeckStore', () => {
  it('seeds built-in starter decks for zero-login guest play', async () => {
    const decks = await browserDeckStore.listDecks();
    expect(decks.length).toBeGreaterThanOrEqual(6);
    expect(decks.some((d) => d.id === 'starter_st1_gaia_red' && d.is_builtin)).toBe(true);
  });

  it('persists, updates, and deletes guest decks with WASM validation', async () => {
    const created = await browserDeckStore.putDeck({
      name: 'Guest Red',
      game_mode: 'standard',
      main_deck: ['ST1-03', 'ST1-03'],
      egg_deck: ['ST1-01'],
    });
    expect(created.id).toMatch(/^guest_/);
    expect(created.is_valid).toBe(true);

    const fetched = await browserDeckStore.getDeck(created.id);
    expect(fetched.name).toBe('Guest Red');

    const updated = await browserDeckStore.putDeck({
      ...fetched,
      name: 'Guest Red v2',
    });
    expect(updated.id).toBe(created.id);
    expect(updated.name).toBe('Guest Red v2');

    await browserDeckStore.deleteDeck(created.id);
    await expect(browserDeckStore.getDeck(created.id)).rejects.toThrow();
  });

  it('supports creating and deleting folders', async () => {
    const folder = await browserDeckStore.createDeckFolder('Meta');
    expect((await browserDeckStore.listDeckFolders()).map((f) => f.name)).toEqual(['Meta']);
    await browserDeckStore.deleteDeckFolder(folder.id);
    expect(await browserDeckStore.listDeckFolders()).toEqual([]);
  });
});
