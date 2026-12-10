import '@testing-library/jest-dom/vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { DndContext } from '@dnd-kit/core';
import { HandZone } from './HandZone';
import { useUiStore } from '@/stores/uiStore';
import type { HandCardInfo } from '@/types/game';

function renderHand(props: Partial<Parameters<typeof HandZone>[0]> = {}) {
  return render(
    <DndContext>
      <HandZone cardIds={['BT24-018']} isOpponent={false} {...props} />
    </DndContext>,
  );
}

describe('HandZone right-click inspect', () => {
  afterEach(() => {
    useUiStore.setState({ handSortMode: 'draw' });
  });

  it('right-clicking your own hand card opens the inspect view and suppresses the native menu', () => {
    const onCardInspect = vi.fn();
    renderHand({ onCardInspect });
    const card = screen.getByTitle('BT24-018');
    const evt = fireEvent.contextMenu(card);
    expect(onCardInspect).toHaveBeenCalledWith('BT24-018');
    expect(evt).toBe(false); // default (native context menu) prevented
  });

  it("right-clicking the opponent's face-down hand does nothing", () => {
    const onCardInspect = vi.fn();
    renderHand({ isOpponent: true, onCardInspect });
    // Opponent cards render face-down (no title attr) — right-click the card wrapper.
    const wrapper = document.querySelector('.ib-hand-card');
    expect(wrapper).not.toBeNull();
    const evt = fireEvent.contextMenu(wrapper!);
    expect(onCardInspect).not.toHaveBeenCalled();
    expect(evt).toBe(false); // still suppress the native menu over the board
  });

  it('visual hand sorting by level preserves original engine hand indices on click', () => {
    useUiStore.setState({ handSortMode: 'level' });
    const onCardClick = vi.fn();
    const handCards: HandCardInfo[] = [
      { cardId: 'BT1-025', cardName: 'WarGreymon', playCost: 12, level: 6, dp: 11000, colors: [0], cardKind: 0, evoCosts: [] },
      { cardId: 'ST1-03', cardName: 'Agumon', playCost: 3, level: 3, dp: 2000, colors: [0], cardKind: 0, evoCosts: [] },
    ];
    renderHand({
      cardIds: ['BT1-025', 'ST1-03'],
      handCards,
      onCardClick,
    });

    const slots = Array.from(document.querySelectorAll<HTMLElement>('[data-hand-index]'));
    // Visually sorted: Lv.3 (orig idx 1) appears first, Lv.6 (orig idx 0) second
    expect(slots.map((el) => el.dataset.handIndex)).toEqual(['1', '0']);

    // Clicking visually first card (Agumon) must dispatch engine hand index 1
    fireEvent.click(screen.getByTitle('Agumon (ST1-03)'));
    expect(onCardClick).toHaveBeenCalledWith(1);

    // Clicking visually second card (WarGreymon) must dispatch engine hand index 0
    fireEvent.click(screen.getByTitle('WarGreymon (BT1-025)'));
    expect(onCardClick).toHaveBeenCalledWith(0);
  });
});
