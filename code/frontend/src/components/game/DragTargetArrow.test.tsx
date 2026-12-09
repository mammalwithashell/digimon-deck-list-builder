import { describe, expect, it } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { DragTargetArrow } from './DragTargetArrow';

describe('DragTargetArrow', () => {
  it('renders nothing when inactive', () => {
    render(<DragTargetArrow active={false} originSelector={null} tone="attack" />);
    expect(screen.queryByTestId('drag-target-arrow')).toBeNull();
  });

  it('renders a live curved SVG targeting arc from origin element to pointer when active', () => {
    const anchor = document.createElement('div');
    anchor.setAttribute('data-slot-id', 'player-0');
    anchor.getBoundingClientRect = () =>
      ({
        left: 100,
        top: 400,
        width: 80,
        height: 112,
        right: 180,
        bottom: 512,
        x: 100,
        y: 400,
        toJSON: () => {},
      }) as DOMRect;
    document.body.appendChild(anchor);

    try {
      const { rerender } = render(
        <DragTargetArrow
          active
          originSelector='[data-slot-id="player-0"]'
          tone="attack"
        />,
      );

      // Hidden before pointer moves away from origin
      expect(screen.queryByTestId('drag-target-arrow')).toBeNull();

      // Move pointer toward enemy side (distance > 22px)
      fireEvent(
        window,
        new MouseEvent('pointermove', { clientX: 320, clientY: 160 }),
      );

      const svg = screen.getByTestId('drag-target-arrow');
      expect(svg).toBeTruthy();
      expect(svg.querySelector('marker#drag-arrow-head-attack')).toBeTruthy();

      // Deactivating clears the arrow immediately
      rerender(
        <DragTargetArrow
          active={false}
          originSelector='[data-slot-id="player-0"]'
          tone="attack"
        />,
      );
      expect(screen.queryByTestId('drag-target-arrow')).toBeNull();
    } finally {
      anchor.remove();
    }
  });
});
