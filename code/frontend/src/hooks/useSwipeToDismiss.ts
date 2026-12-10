/**
 * Lightweight downward swipe-to-dismiss touch hook for mobile bottom sheets
 * and floating inspector panels (inspired by Aegis `useSwipeToDismiss`).
 *
 * Attach `handlers` to the sheet header/grabber and apply `offsetY` as
 * `transform: translateY(${offsetY}px)` on the sheet container.
 */

import { useCallback, useRef, useState, type TouchEventHandler } from 'react';

interface UseSwipeToDismissOptions {
  onDismiss: () => void;
  thresholdPx?: number;
  enabled?: boolean;
}

export interface SwipeToDismissResult {
  offsetY: number;
  isSwiping: boolean;
  handlers: {
    onTouchStart: TouchEventHandler<HTMLElement>;
    onTouchMove: TouchEventHandler<HTMLElement>;
    onTouchEnd: TouchEventHandler<HTMLElement>;
    onTouchCancel: TouchEventHandler<HTMLElement>;
  };
}

export function useSwipeToDismiss({
  onDismiss,
  thresholdPx = 72,
  enabled = true,
}: UseSwipeToDismissOptions): SwipeToDismissResult {
  const startYRef = useRef<number | null>(null);
  const startTimeRef = useRef<number>(0);
  const [offsetY, setOffsetY] = useState(0);
  const [isSwiping, setIsSwiping] = useState(false);

  const reset = useCallback(() => {
    startYRef.current = null;
    setIsSwiping(false);
    setOffsetY(0);
  }, []);

  const onTouchStart: TouchEventHandler<HTMLElement> = useCallback(
    (e) => {
      if (!enabled || e.touches.length !== 1) return;
      const touch = e.touches[0];
      if (!touch) return;
      startYRef.current = touch.clientY;
      startTimeRef.current = Date.now();
      setIsSwiping(true);
    },
    [enabled],
  );

  const onTouchMove: TouchEventHandler<HTMLElement> = useCallback(
    (e) => {
      if (startYRef.current == null || e.touches.length !== 1) return;
      const touch = e.touches[0];
      if (!touch) return;
      const delta = touch.clientY - startYRef.current;
      if (delta > 0) {
        setOffsetY(delta);
      } else {
        setOffsetY(0);
      }
    },
    [],
  );

  const onTouchEnd: TouchEventHandler<HTMLElement> = useCallback(() => {
    if (startYRef.current == null) return;
    const elapsed = Math.max(1, Date.now() - startTimeRef.current);
    const velocity = offsetY / elapsed; // px/ms
    const shouldDismiss = offsetY >= thresholdPx || (offsetY >= 36 && velocity > 0.45);
    reset();
    if (shouldDismiss) {
      onDismiss();
    }
  }, [offsetY, thresholdPx, reset, onDismiss]);

  return {
    offsetY,
    isSwiping,
    handlers: {
      onTouchStart,
      onTouchMove,
      onTouchEnd,
      onTouchCancel: reset,
    },
  };
}
