import { describe, expect, it, vi } from 'vitest';
import { render } from '@testing-library/react';
import { GamePhase } from '@/types/game';
import { MemoryBand } from './MemoryBand';

describe('MemoryBand mobile scrolling', () => {
  it('centers the active memory bead when the track overflows horizontally', () => {
    const { container, rerender } = render(
      <MemoryBand
        value={3}
        localPlayer={1}
        currentPhase={GamePhase.Main}
        currentPlayer={1}
        actionMask={new Array(2192).fill(0)}
        isGameOver={false}
        onAction={vi.fn()}
      />,
    );

    const track = container.querySelector<HTMLDivElement>('.hs-memory-track');
    expect(track).not.toBeNull();
    Object.defineProperty(track!, 'scrollWidth', { configurable: true, value: 600 });
    Object.defineProperty(track!, 'clientWidth', { configurable: true, value: 240 });

    const active = track!.querySelector<HTMLElement>('.hs-mem-bead.is-active');
    expect(active).not.toBeNull();
    Object.defineProperty(active!, 'offsetLeft', { configurable: true, value: 320 });
    Object.defineProperty(active!, 'offsetWidth', { configurable: true, value: 20 });

    rerender(
      <MemoryBand
        value={-2}
        localPlayer={1}
        currentPhase={GamePhase.Main}
        currentPlayer={1}
        actionMask={new Array(2192).fill(0)}
        isGameOver={false}
        onAction={vi.fn()}
      />,
    );

    const nextActive = track!.querySelector<HTMLElement>('.hs-mem-bead.is-active');
    expect(nextActive?.textContent).toBe('2');
  });
});
