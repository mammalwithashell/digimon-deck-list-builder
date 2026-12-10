/**
 * Pure visual hand sorting helper.
 *
 * Returns an ordered array of **original engine hand indices** (`0..N-1`) so
 * the player can sort their hand visually by Level, Play Cost, or Color while
 * every click, drag, and action-mask lookup continues to reference the exact
 * engine hand index (`ACTION_PLAY_CARD + origIdx`, `DIGIVOLVE`, `SELECT_HAND`).
 */

import type { HandCardInfo } from '@/types/game';

export type HandSortMode = 'draw' | 'level' | 'cost' | 'color';

export const HAND_SORT_MODES: readonly { value: HandSortMode; label: string }[] = [
  { value: 'draw', label: 'Draw' },
  { value: 'level', label: 'Level' },
  { value: 'cost', label: 'Cost' },
  { value: 'color', label: 'Color' },
] as const;

/**
 * Compute visual ordering of original hand indices.
 * Stable tie-breaker always falls back to original index so cards never jitter.
 */
export function sortHandIndices(
  totalCount: number,
  handCards: HandCardInfo[] | undefined,
  mode: HandSortMode,
): number[] {
  const indices = Array.from({ length: totalCount }, (_, i) => i);
  if (mode === 'draw' || !handCards || handCards.length === 0) {
    return indices;
  }

  return indices.sort((a, b) => {
    const ca = handCards[a];
    const cb = handCards[b];
    if (!ca && !cb) return a - b;
    if (!ca) return 1;
    if (!cb) return -1;

    let cmp = 0;
    if (mode === 'level') {
      // Digimon sorted ascending by level (Lv.3 -> Lv.7), then Tamers, then Options.
      const rankA = ca.cardKind === 0 ? (ca.level ?? 9) : 20 + ca.cardKind;
      const rankB = cb.cardKind === 0 ? (cb.level ?? 9) : 20 + cb.cardKind;
      cmp = rankA - rankB;
      if (cmp === 0) cmp = (ca.playCost ?? 99) - (cb.playCost ?? 99);
    } else if (mode === 'cost') {
      cmp = (ca.playCost ?? 99) - (cb.playCost ?? 99);
      if (cmp === 0) cmp = (ca.level ?? 99) - (cb.level ?? 99);
    } else if (mode === 'color') {
      const colA = ca.colors[0] ?? 99;
      const colB = cb.colors[0] ?? 99;
      cmp = colA - colB;
      if (cmp === 0) cmp = (ca.level ?? 99) - (cb.level ?? 99);
      if (cmp === 0) cmp = (ca.playCost ?? 99) - (cb.playCost ?? 99);
    }

    if (cmp !== 0) return cmp;
    const idCmp = (ca.cardId ?? '').localeCompare(cb.cardId ?? '');
    return idCmp !== 0 ? idCmp : a - b;
  });
}
