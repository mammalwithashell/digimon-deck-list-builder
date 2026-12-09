import { describe, expect, it } from 'vitest';
import { sortHandIndices } from './handSort';
import type { HandCardInfo } from '@/types/game';

const mkCard = (
  cardId: string,
  overrides: Partial<HandCardInfo> = {},
): HandCardInfo => ({
  cardId,
  cardName: cardId,
  playCost: 3,
  level: 3,
  dp: 2000,
  colors: [0],
  cardKind: 0,
  evoCosts: [],
  ...overrides,
});

describe('sortHandIndices', () => {
  const sample: HandCardInfo[] = [
    mkCard('BT1-025', { level: 6, playCost: 12, colors: [0], cardKind: 0 }), // idx 0: Red Lv.6 cost 12
    mkCard('BT1-085', { level: null, playCost: 4, colors: [0], cardKind: 1 }), // idx 1: Red Tamer cost 4
    mkCard('ST1-03', { level: 3, playCost: 3, colors: [0], cardKind: 0 }), // idx 2: Red Lv.3 cost 3
    mkCard('ST2-03', { level: 3, playCost: 3, colors: [1], cardKind: 0 }), // idx 3: Blue Lv.3 cost 3
    mkCard('ST1-16', { level: null, playCost: 8, colors: [0], cardKind: 2 }), // idx 4: Red Option cost 8
    mkCard('ST1-07', { level: 4, playCost: 5, colors: [0], cardKind: 0 }), // idx 5: Red Lv.4 cost 5
  ];

  it('preserves exact engine draw order in draw mode', () => {
    expect(sortHandIndices(sample.length, sample, 'draw')).toEqual([0, 1, 2, 3, 4, 5]);
  });

  it('sorts Digimon ascending by level then Tamers then Options while preserving original indices', () => {
    const ordered = sortHandIndices(sample.length, sample, 'level');
    // Lv.3 (ST1-03=2, ST2-03=3) -> Lv.4 (5) -> Lv.6 (0) -> Tamer (1) -> Option (4)
    expect(ordered).toEqual([2, 3, 5, 0, 1, 4]);
    // Every original engine index appears exactly once
    expect([...ordered].sort((a, b) => a - b)).toEqual([0, 1, 2, 3, 4, 5]);
  });

  it('sorts ascending by play cost in cost mode', () => {
    const ordered = sortHandIndices(sample.length, sample, 'cost');
    // cost 3 (2, 3) -> cost 4 (1) -> cost 5 (5) -> cost 8 (4) -> cost 12 (0)
    expect(ordered).toEqual([2, 3, 1, 5, 4, 0]);
  });

  it('groups by primary color then level then cost in color mode', () => {
    const ordered = sortHandIndices(sample.length, sample, 'color');
    // color 0: Lv.3(2), Lv.4(5), Lv.6(0), Tamer cost 4(1), Option cost 8(4); color 1: Lv.3(3)
    expect(ordered).toEqual([2, 5, 0, 1, 4, 3]);
  });

  it('falls back safely when handCards metadata is missing', () => {
    expect(sortHandIndices(4, undefined, 'level')).toEqual([0, 1, 2, 3]);
    expect(sortHandIndices(4, [], 'cost')).toEqual([0, 1, 2, 3]);
  });
});
