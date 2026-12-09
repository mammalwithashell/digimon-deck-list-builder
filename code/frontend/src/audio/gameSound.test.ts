import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { playGameSound, triggerHaptic } from './gameSound';
import { useUiStore } from '@/stores/uiStore';

describe('gameSound & haptics', () => {
  const origVibrate = navigator.vibrate;

  beforeEach(() => {
    useUiStore.setState({
      soundEnabled: true,
      soundVolume: 0.5,
      hapticsEnabled: true,
    });
  });

  afterEach(() => {
    Object.defineProperty(navigator, 'vibrate', {
      configurable: true,
      value: origVibrate,
    });
    vi.restoreAllMocks();
  });

  it('safely no-ops playGameSound in jsdom when AudioContext is absent', () => {
    expect(() => playGameSound('cardPlay')).not.toThrow();
    expect(() => playGameSound('digivolve')).not.toThrow();
    expect(() => playGameSound('victory')).not.toThrow();
  });

  it('respects soundEnabled and soundVolume = 0 gating', () => {
    const spy = vi.fn();
    Object.defineProperty(window, 'AudioContext', {
      configurable: true,
      value: spy,
    });

    useUiStore.setState({ soundEnabled: false, soundVolume: 0.5 });
    playGameSound('attack');
    expect(spy).not.toHaveBeenCalled();

    useUiStore.setState({ soundEnabled: true, soundVolume: 0 });
    playGameSound('attack');
    expect(spy).not.toHaveBeenCalled();

    Object.defineProperty(window, 'AudioContext', {
      configurable: true,
      value: undefined,
    });
  });

  it('invokes navigator.vibrate with expected patterns when hapticsEnabled is true', () => {
    const vibrate = vi.fn();
    Object.defineProperty(navigator, 'vibrate', {
      configurable: true,
      value: vibrate,
    });

    triggerHaptic('light');
    expect(vibrate).toHaveBeenLastCalledWith(10);

    triggerHaptic('medium');
    expect(vibrate).toHaveBeenLastCalledWith(20);

    triggerHaptic('heavy');
    expect(vibrate).toHaveBeenLastCalledWith([22, 28, 34]);
  });

  it('suppresses vibration when hapticsEnabled is false', () => {
    const vibrate = vi.fn();
    Object.defineProperty(navigator, 'vibrate', {
      configurable: true,
      value: vibrate,
    });

    useUiStore.setState({ hapticsEnabled: false });
    triggerHaptic('heavy');
    expect(vibrate).not.toHaveBeenCalled();
  });
});
