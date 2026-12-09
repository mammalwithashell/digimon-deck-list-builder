/**
 * Zero-login browser deck & folder store for the Split-WASM web target.
 *
 * Persists user-created decks and folders in `localStorage`, merges the 6
 * read-only built-in `STARTER_DECKS` (ST1–ST6) so guests can launch a match
 * immediately, and validates every saved deck locally via `digimon-engine-wasm`.
 */

import { STARTER_DECKS } from '@/features/play/starterDecks.generated';
import { callWasmWorker } from '@/wasm/wasmEngineClient';
import type { DeckFolder, DeckResponse, DeckSummary } from '@/types/deck';

const DECKS_KEY = 'digimon.wasm.decks.v1';
const FOLDERS_KEY = 'digimon.wasm.folders.v1';

function readJson<T>(key: string, fallback: T): T {
  if (typeof localStorage === 'undefined') return fallback;
  try {
    const raw = localStorage.getItem(key);
    if (!raw) return fallback;
    return JSON.parse(raw) as T;
  } catch {
    return fallback;
  }
}

function writeJson<T>(key: string, value: T): void {
  if (typeof localStorage === 'undefined') return;
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Storage quota exceeded or private browsing — fail gracefully.
  }
}

function loadUserDecks(): DeckResponse[] {
  return readJson<DeckResponse[]>(DECKS_KEY, []);
}

function saveUserDecks(decks: DeckResponse[]): void {
  writeJson(DECKS_KEY, decks);
}

function loadFolders(): DeckFolder[] {
  return readJson<DeckFolder[]>(FOLDERS_KEY, []);
}

function saveFolders(folders: DeckFolder[]): void {
  writeJson(FOLDERS_KEY, folders);
}

function toSummary(d: DeckResponse): DeckSummary {
  return {
    id: d.id,
    name: d.name,
    description: d.description ?? '',
    game_mode: d.game_mode,
    card_count: d.main_deck.length + d.egg_deck.length,
    main_count: d.main_deck.length,
    egg_count: d.egg_deck.length,
    is_valid: d.is_valid,
    is_public: d.is_public,
    is_builtin: d.is_builtin,
    folder_id: d.folder_id ?? null,
    is_pinned: d.is_pinned ?? false,
    deck_icon_card_id: d.commander_id ?? d.main_deck[0] ?? null,
    tags: d.tags ?? [],
    meta_tier: d.meta_tier ?? null,
    meta_archetype: d.meta_archetype ?? null,
    created_at: d.created_at,
    updated_at: d.updated_at,
  };
}

export async function listDecks(gameMode?: string): Promise<DeckSummary[]> {
  const all: DeckResponse[] = [...loadUserDecks(), ...STARTER_DECKS];
  const filtered = gameMode
    ? all.filter((d) => d.game_mode === gameMode)
    : all;
  return filtered.map(toSummary);
}

export async function getDeck(deckId: string): Promise<DeckResponse> {
  const builtin = STARTER_DECKS.find((d) => d.id === deckId);
  if (builtin) return { ...builtin };
  const found = loadUserDecks().find((d) => d.id === deckId);
  if (!found) {
    throw new Error(`Deck '${deckId}' not found`);
  }
  return found;
}

export async function putDeck(
  deck: Partial<DeckResponse> & {
    name: string;
    game_mode: string;
    main_deck: string[];
    egg_deck: string[];
  },
): Promise<DeckResponse> {
  let isValid = deck.is_valid ?? false;
  let validationErrors = deck.validation_errors ?? [];
  try {
    const res = await callWasmWorker<{
      is_valid: boolean;
      errors: string[];
      warnings: string[];
    }>('deck_validate', {
      main_deck: deck.main_deck,
      egg_deck: deck.egg_deck,
      game_mode: deck.game_mode || 'standard',
    });
    isValid = res.is_valid;
    validationErrors = res.errors;
  } catch (err) {
    console.warn('browserDeckStore.putDeck: WASM validation failed', err);
  }

  const decks = loadUserDecks();
  const now = new Date().toISOString();
  const existingIdx = deck.id ? decks.findIndex((d) => d.id === deck.id) : -1;
  const existing = existingIdx >= 0 ? decks[existingIdx] : undefined;
  const id =
    deck.id && !deck.id.startsWith('starter_')
      ? deck.id
      : `guest_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 7)}`;

  const saved: DeckResponse = {
    id,
    owner_id: 'guest',
    folder_id: deck.folder_id !== undefined ? deck.folder_id : (existing?.folder_id ?? null),
    name: deck.name,
    description: deck.description ?? existing?.description ?? '',
    game_mode: deck.game_mode || existing?.game_mode || 'standard',
    main_deck: deck.main_deck,
    egg_deck: deck.egg_deck,
    main_deck_alt_arts: deck.main_deck_alt_arts ?? existing?.main_deck_alt_arts ?? [],
    egg_deck_alt_arts: deck.egg_deck_alt_arts ?? existing?.egg_deck_alt_arts ?? [],
    commander_id: deck.commander_id !== undefined ? deck.commander_id : (existing?.commander_id ?? null),
    is_valid: isValid,
    validation_errors: validationErrors,
    is_public: false,
    is_pinned: deck.is_pinned ?? existing?.is_pinned ?? false,
    is_builtin: false,
    tags: deck.tags ?? existing?.tags ?? [],
    meta_tier: deck.meta_tier ?? existing?.meta_tier ?? null,
    meta_archetype: deck.meta_archetype ?? existing?.meta_archetype ?? null,
    created_at: existing?.created_at ?? now,
    updated_at: now,
  };

  if (existingIdx >= 0) {
    decks[existingIdx] = saved;
  } else {
    decks.unshift(saved);
  }
  saveUserDecks(decks);
  return saved;
}

export async function updateDeckLibraryFields(
  deckId: string,
  params: { folder_id?: string | null; is_pinned?: boolean },
): Promise<DeckResponse> {
  const existing = await getDeck(deckId);
  if (existing.is_builtin) {
    throw new Error('Starter decks are read-only — duplicate the deck first to edit it.');
  }
  return putDeck({
    ...existing,
    folder_id: params.folder_id !== undefined ? params.folder_id : existing.folder_id,
    is_pinned: params.is_pinned !== undefined ? params.is_pinned : existing.is_pinned,
  });
}

export async function deleteDeck(deckId: string): Promise<void> {
  const decks = loadUserDecks().filter((d) => d.id !== deckId);
  saveUserDecks(decks);
}

export async function listDeckFolders(): Promise<DeckFolder[]> {
  return loadFolders();
}

export async function createDeckFolder(name: string): Promise<DeckFolder> {
  const folders = loadFolders();
  const now = new Date().toISOString();
  const folder: DeckFolder = {
    id: `folder_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`,
    owner_id: 'guest',
    name,
    sort_order: folders.length,
    created_at: now,
    updated_at: now,
  };
  folders.push(folder);
  saveFolders(folders);
  return folder;
}

export async function updateDeckFolder(
  folderId: string,
  params: { name?: string; sort_order?: number },
): Promise<DeckFolder> {
  const folders = loadFolders();
  const idx = folders.findIndex((f) => f.id === folderId);
  if (idx < 0 || !folders[idx]) {
    throw new Error(`Folder '${folderId}' not found`);
  }
  const updated: DeckFolder = {
    ...folders[idx],
    ...(params.name !== undefined ? { name: params.name } : {}),
    ...(params.sort_order !== undefined ? { sort_order: params.sort_order } : {}),
    updated_at: new Date().toISOString(),
  };
  folders[idx] = updated;
  saveFolders(folders);
  return updated;
}

export async function deleteDeckFolder(folderId: string): Promise<void> {
  const folders = loadFolders().filter((f) => f.id !== folderId);
  saveFolders(folders);
  const decks = loadUserDecks().map((d) =>
    d.folder_id === folderId ? { ...d, folder_id: null } : d,
  );
  saveUserDecks(decks);
}
