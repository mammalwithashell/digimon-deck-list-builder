/**
 * Live curved SVG targeting arrow rendered while dragging an attacker Digimon
 * or a hand card toward a field/security target (inspired by Aegis
 * `useTrackingArrow` / `useAttackPreviewArrow`).
 *
 * Tracks both mouse (`pointermove`) and touch (`touchmove`) coordinates in real
 * time and draws a smooth quadratic Bezier arc from the drag origin slot to
 * the live pointer with an animated pulsing reticle at the tip.
 */

import { useEffect, useState } from 'react';

export interface DragTargetArrowProps {
  /** Whether a drag that targets a board/security destination is active. */
  active: boolean;
  /** Origin slot data-slot-id (e.g. "player-2") or initial client coords. */
  originSelector?: string | null;
  /** Visual tone: red-amber for attacks, cyan-accent for digivolve/play. */
  tone: 'attack' | 'digivolve';
}

interface Point {
  x: number;
  y: number;
}

export function DragTargetArrow({
  active,
  originSelector,
  tone,
}: DragTargetArrowProps) {
  const [origin, setOrigin] = useState<Point | null>(null);
  const [pointer, setPointer] = useState<Point | null>(null);

  useEffect(() => {
    if (!active) {
      setOrigin(null);
      setPointer(null);
      return;
    }

    const resolveOrigin = (): Point | null => {
      if (!originSelector) return null;
      const el = document.querySelector<HTMLElement>(originSelector);
      if (!el) return null;
      const rect = el.getBoundingClientRect();
      return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
    };

    const initialOrigin = resolveOrigin();
    setOrigin(initialOrigin);

    const onPointerMove = (e: PointerEvent) => {
      setPointer({ x: e.clientX, y: e.clientY });
      if (!initialOrigin) {
        setOrigin((prev) => prev ?? { x: e.clientX, y: e.clientY });
      }
    };

    const onTouchMove = (e: TouchEvent) => {
      const touch = e.touches[0];
      if (!touch) return;
      setPointer({ x: touch.clientX, y: touch.clientY });
      if (!initialOrigin) {
        setOrigin((prev) => prev ?? { x: touch.clientX, y: touch.clientY });
      }
    };

    window.addEventListener('pointermove', onPointerMove, { passive: true });
    window.addEventListener('touchmove', onTouchMove, { passive: true });
    return () => {
      window.removeEventListener('pointermove', onPointerMove);
      window.removeEventListener('touchmove', onTouchMove);
    };
  }, [active, originSelector]);

  if (!active || !origin || !pointer) return null;

  const dx = pointer.x - origin.x;
  const dy = pointer.y - origin.y;
  const dist = Math.hypot(dx, dy);
  if (dist < 22) return null;

  // Lift the Bezier control point slightly upward for a crisp tactical arc.
  const midX = (origin.x + pointer.x) / 2;
  const midY = (origin.y + pointer.y) / 2 - Math.min(72, dist * 0.22);
  const path = `M ${origin.x} ${origin.y} Q ${midX} ${midY} ${pointer.x} ${pointer.y}`;

  const strokeColor = tone === 'attack' ? '#f97316' : '#38bdf8';
  const glowColor = tone === 'attack' ? 'rgba(239, 68, 68, 0.55)' : 'rgba(56, 189, 248, 0.5)';
  const markerId = `drag-arrow-head-${tone}`;

  return (
    <svg
      data-testid="drag-target-arrow"
      className="fixed inset-0 w-screen h-screen pointer-events-none z-[55]"
      aria-hidden="true"
    >
      <defs>
        <marker
          id={markerId}
          viewBox="0 0 12 12"
          refX="9"
          refY="6"
          markerWidth="8"
          markerHeight="8"
          orient="auto-start-reverse"
        >
          <path d="M 1 1.5 L 11 6 L 1 10.5 L 3.4 6 Z" fill={strokeColor} />
        </marker>
      </defs>

      {/* Soft outer glow */}
      <path
        d={path}
        fill="none"
        stroke={glowColor}
        strokeWidth="10"
        strokeLinecap="round"
      />
      {/* Crisp animated dashed core */}
      <path
        d={path}
        fill="none"
        stroke={strokeColor}
        strokeWidth="3.5"
        strokeDasharray="10 6"
        strokeLinecap="round"
        markerEnd={`url(#${markerId})`}
      />
      {/* Origin anchor dot */}
      <circle cx={origin.x} cy={origin.y} r="6" fill={strokeColor} opacity="0.85" />
      {/* Target reticle */}
      <circle
        cx={pointer.x}
        cy={pointer.y}
        r="14"
        fill="none"
        stroke={strokeColor}
        strokeWidth="2"
        strokeDasharray="4 4"
        opacity="0.9"
      />
    </svg>
  );
}
