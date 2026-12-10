/**
 * Stationary long-press touch gesture hook for inspecting cards on phones and
 * tablets where right-click isn't natural (inspired by Aegis `pressGesture`).
 *
 * Cancels immediately if the finger moves > `moveTolerancePx` (so dragging or
 * scrolling hand cards is never interrupted) and suppresses the trailing click
 * when a long-press fires.
 */

import { useCallback, useEffect, useRef, type TouchEventHandler } from 'react';
import { triggerHaptic } from '@/audio/gameSound';

interface UseLongPressOptions {
  onLongPress?: () => void;
  delayMs?: number;
  moveTolerancePx?: number;
}

export function useLongPress({
  onLongPress,
  delayMs = 420,
  moveTolerancePx = 10,
}: UseLongPressOptions) {
  const timerRef = useRef<number | null>(null);
  const startPosRef = useRef<{ x: number; y: number } | null>(null);
  const firedRef = useRef(false);

  const clear = useCallback(() => {
    if (timerRef.current != null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    startPosRef.current = null;
  }, []);

  useEffect(() => clear, [clear]);

  const onTouchStart: TouchEventHandler<HTMLElement> = useCallback(
    (e) => {
      if (!onLongPress || e.touches.length !== 1) return;
      const touch = e.touches[0];
      if (!touch) return;
      firedRef.current = false;
      startPosRef.current = { x: touch.clientX, y: touch.clientY };
      timerRef.current = window.setTimeout(() => {
        firedRef.current = true;
        timerRef.current = null;
        triggerHaptic('light');
        onLongPress();
      }, delayMs);
    },
    [onLongPress, delayMs],
  );

  const onTouchMove: TouchEventHandler<HTMLElement> = useCallback(
    (e) => {
      if (!startPosRef.current || e.touches.length !== 1) return;
      const touch = e.touches[0];
      if (!touch) return;
      const dx = Math.abs(touch.clientX - startPosRef.current.x);
      const dy = Math.abs(touch.clientY - startPosRef.current.y);
      if (dx > moveTolerancePx || dy > moveTolerancePx) {
        clear();
      }
    },
    [moveTolerancePx, clear],
  );

  const consumeLongPress = useCallback((): boolean => {
    if (firedRef.current) {
      firedRef.current = false;
      return true;
    }
    return false;
  }, []);

  const onTouchEnd: TouchEventHandler<HTMLElement> = useCallback(() => {
    clear();
  }, [clear]);

  return {
    consumeLongPress,
    touchHandlers: {
      onTouchStart,
      onTouchMove,
      onTouchEnd,
      onTouchCancel: onTouchEnd,
    },
  };
}
