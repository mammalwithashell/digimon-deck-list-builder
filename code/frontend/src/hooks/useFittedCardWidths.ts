/**
 * Dynamic board card width fitter (inspired by Aegis `useFittedCardWidths`).
 *
 * Measures the battle area's available width with `ResizeObserver` and scales
 * Digimon cards down smoothly as the widest lane fills up (preserving exact
 * 1 : 1.4 card aspect ratio), clamping to a readable minimum before horizontal
 * scrolling engages.
 */

import { useEffect, useState, type RefObject } from 'react';

export interface FittedCardSize {
  width: number;
  height: number;
  isCompressed: boolean;
}

const CARD_ASPECT = 1.4;

export function computeFittedCardWidth(params: {
  containerWidth: number;
  maxCardsInLane: number;
  isCompactViewport: boolean;
}): FittedCardSize {
  const { containerWidth, maxCardsInLane, isCompactViewport } = params;
  const maxWidth = isCompactViewport ? 68 : 96;
  const minWidth = isCompactViewport ? 48 : 64;
  const gap = isCompactViewport ? 6 : 10;
  const pad = isCompactViewport ? 8 : 20;

  if (containerWidth <= 0 || maxCardsInLane <= 1) {
    return {
      width: maxWidth,
      height: Math.round(maxWidth * CARD_ASPECT),
      isCompressed: false,
    };
  }

  const usable = Math.max(0, containerWidth - pad - gap * (maxCardsInLane - 1));
  // Reserve a small allowance per slot for link peeks / suspended rotation margins.
  const rawWidth = Math.floor(usable / maxCardsInLane);
  const clamped = Math.max(minWidth, Math.min(maxWidth, rawWidth));

  return {
    width: clamped,
    height: Math.round(clamped * CARD_ASPECT),
    isCompressed: clamped < maxWidth,
  };
}

export function useFittedCardWidths(
  containerRef: RefObject<HTMLElement | null>,
  maxCardsInLane: number,
): FittedCardSize | null {
  const [containerWidth, setContainerWidth] = useState<number>(0);

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;

    const update = () => {
      const next = Math.round(el.clientWidth);
      if (next > 0) setContainerWidth(next);
    };
    update();

    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, [containerRef]);

  if (containerWidth <= 0) return null;

  const isCompactViewport =
    typeof window !== 'undefined' ? window.innerWidth <= 900 : containerWidth < 460;

  return computeFittedCardWidth({
    containerWidth,
    maxCardsInLane,
    isCompactViewport,
  });
}
