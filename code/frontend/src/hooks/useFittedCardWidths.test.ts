import { describe, expect, it } from 'vitest';
import { computeFittedCardWidth } from './useFittedCardWidths';

describe('computeFittedCardWidth', () => {
  it('returns uncompressed max size when lane has plenty of room on desktop', () => {
    const size = computeFittedCardWidth({
      containerWidth: 720,
      maxCardsInLane: 4,
      isCompactViewport: false,
    });
    expect(size.width).toBe(96);
    expect(size.height).toBe(Math.round(96 * 1.4));
    expect(size.isCompressed).toBe(false);
  });

  it('compresses cards smoothly as desktop lane crowds up and preserves 1:1.4 aspect ratio', () => {
    const size = computeFittedCardWidth({
      containerWidth: 560,
      maxCardsInLane: 7,
      isCompactViewport: false,
    });
    expect(size.isCompressed).toBe(true);
    expect(size.width).toBeGreaterThanOrEqual(64);
    expect(size.width).toBeLessThan(96);
    expect(size.height).toBe(Math.round(size.width * 1.4));
  });

  it('clamps to minimum readable width on extreme board congestion', () => {
    const desktop = computeFittedCardWidth({
      containerWidth: 420,
      maxCardsInLane: 12,
      isCompactViewport: false,
    });
    expect(desktop.width).toBe(64);
    expect(desktop.isCompressed).toBe(true);

    const mobile = computeFittedCardWidth({
      containerWidth: 320,
      maxCardsInLane: 10,
      isCompactViewport: true,
    });
    expect(mobile.width).toBe(48);
    expect(mobile.height).toBe(Math.round(48 * 1.4));
    expect(mobile.isCompressed).toBe(true);
  });

  it('handles 0 or 1 card gracefully without compression', () => {
    const empty = computeFittedCardWidth({
      containerWidth: 360,
      maxCardsInLane: 0,
      isCompactViewport: true,
    });
    expect(empty.width).toBe(68);
    expect(empty.isCompressed).toBe(false);
  });
});
