/**
 * Lightweight Web Audio synthesizer + mobile haptics for match feedback.
 *
 * Uses zero external audio files — every cue is synthesized procedurally via
 * Web Audio oscillators/noise envelopes (< 3 KB gzipped) and gated by the
 * user's `soundEnabled` / `soundVolume` / `hapticsEnabled` preferences in
 * `uiStore`. Safely no-ops in headless/SSR/jsdom environments.
 */

import { useUiStore } from '@/stores/uiStore';

export type GameSoundKind =
  | 'cardPlay'
  | 'digivolve'
  | 'attack'
  | 'securityBreak'
  | 'memoryGain'
  | 'memoryLoss'
  | 'yourTurn'
  | 'victory'
  | 'defeat'
  | 'uiClick';

export type HapticKind = 'light' | 'medium' | 'heavy';

let sharedCtx: AudioContext | null = null;
let noiseBuffer: AudioBuffer | null = null;

function getAudioContext(): AudioContext | null {
  if (typeof window === 'undefined') return null;
  const Ctor =
    window.AudioContext ??
    (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
  if (!Ctor) return null;
  if (!sharedCtx) {
    try {
      sharedCtx = new Ctor();
    } catch {
      return null;
    }
  }
  if (sharedCtx.state === 'suspended') {
    void sharedCtx.resume().catch(() => {});
  }
  return sharedCtx;
}

/** Call inside a pointer/key event to unlock AudioContext on iOS/Chrome. */
export function unlockGameAudio(): void {
  const ctx = getAudioContext();
  if (ctx && ctx.state === 'suspended') {
    void ctx.resume().catch(() => {});
  }
}

function getNoiseBuffer(ctx: AudioContext): AudioBuffer {
  if (noiseBuffer && noiseBuffer.sampleRate === ctx.sampleRate) {
    return noiseBuffer;
  }
  const length = Math.floor(ctx.sampleRate * 0.25);
  const buffer = ctx.createBuffer(1, length, ctx.sampleRate);
  const data = buffer.getChannelData(0);
  for (let i = 0; i < length; i += 1) {
    data[i] = Math.random() * 2 - 1;
  }
  noiseBuffer = buffer;
  return buffer;
}

function playTone(
  ctx: AudioContext,
  opts: {
    freq: number;
    endFreq?: number;
    type?: OscillatorType;
    startOffset?: number;
    duration: number;
    gain: number;
  },
): void {
  const now = ctx.currentTime + (opts.startOffset ?? 0);
  const osc = ctx.createOscillator();
  const amp = ctx.createGain();

  osc.type = opts.type ?? 'triangle';
  osc.frequency.setValueAtTime(opts.freq, now);
  if (opts.endFreq != null) {
    osc.frequency.exponentialRampToValueAtTime(
      Math.max(20, opts.endFreq),
      now + opts.duration,
    );
  }

  amp.gain.setValueAtTime(0.0001, now);
  amp.gain.linearRampToValueAtTime(Math.max(0.0001, opts.gain), now + 0.01);
  amp.gain.exponentialRampToValueAtTime(0.0001, now + opts.duration);

  osc.connect(amp);
  amp.connect(ctx.destination);
  osc.start(now);
  osc.stop(now + opts.duration + 0.02);
}

function playNoiseBurst(
  ctx: AudioContext,
  opts: {
    startOffset?: number;
    duration: number;
    gain: number;
    filterFreq: number;
    filterType?: BiquadFilterType;
  },
): void {
  const now = ctx.currentTime + (opts.startOffset ?? 0);
  const src = ctx.createBufferSource();
  src.buffer = getNoiseBuffer(ctx);

  const filter = ctx.createBiquadFilter();
  filter.type = opts.filterType ?? 'bandpass';
  filter.frequency.setValueAtTime(opts.filterFreq, now);

  const amp = ctx.createGain();
  amp.gain.setValueAtTime(Math.max(0.0001, opts.gain), now);
  amp.gain.exponentialRampToValueAtTime(0.0001, now + opts.duration);

  src.connect(filter);
  filter.connect(amp);
  amp.connect(ctx.destination);
  src.start(now);
  src.stop(now + opts.duration + 0.02);
}

export function triggerHaptic(kind: HapticKind): void {
  if (typeof navigator === 'undefined' || typeof navigator.vibrate !== 'function') {
    return;
  }
  const { hapticsEnabled } = useUiStore.getState();
  if (!hapticsEnabled) return;

  try {
    if (kind === 'light') navigator.vibrate(10);
    else if (kind === 'medium') navigator.vibrate(20);
    else navigator.vibrate([22, 28, 34]);
  } catch {
    // Ignore restricted/unsupported vibration calls.
  }
}

export function playGameSound(kind: GameSoundKind): void {
  const { soundEnabled, soundVolume } = useUiStore.getState();
  if (!soundEnabled || soundVolume <= 0) return;

  const ctx = getAudioContext();
  if (!ctx) return;

  const v = Math.min(1, Math.max(0, soundVolume)) * 0.35;

  switch (kind) {
    case 'uiClick':
      playTone(ctx, { freq: 680, endFreq: 420, type: 'sine', duration: 0.045, gain: v * 0.4 });
      break;

    case 'cardPlay':
      playNoiseBurst(ctx, { duration: 0.06, gain: v * 0.45, filterFreq: 1600, filterType: 'highpass' });
      playTone(ctx, { freq: 210, endFreq: 95, type: 'triangle', duration: 0.11, gain: v * 0.85 });
      break;

    case 'digivolve':
      playTone(ctx, { freq: 523.25, type: 'triangle', startOffset: 0, duration: 0.14, gain: v * 0.7 });
      playTone(ctx, { freq: 783.99, type: 'triangle', startOffset: 0.07, duration: 0.16, gain: v * 0.75 });
      playTone(ctx, { freq: 1046.5, type: 'sine', startOffset: 0.14, duration: 0.28, gain: v * 0.85 });
      break;

    case 'attack':
      playNoiseBurst(ctx, { duration: 0.14, gain: v * 0.9, filterFreq: 900, filterType: 'bandpass' });
      playTone(ctx, { freq: 320, endFreq: 72, type: 'sawtooth', duration: 0.16, gain: v * 0.65 });
      break;

    case 'securityBreak':
      playNoiseBurst(ctx, { duration: 0.18, gain: v * 1.0, filterFreq: 2400, filterType: 'highpass' });
      playTone(ctx, { freq: 880, endFreq: 220, type: 'sawtooth', duration: 0.22, gain: v * 0.6 });
      playTone(ctx, { freq: 1320, endFreq: 440, type: 'triangle', startOffset: 0.03, duration: 0.2, gain: v * 0.55 });
      break;

    case 'memoryGain':
      playTone(ctx, { freq: 620, endFreq: 780, type: 'sine', duration: 0.08, gain: v * 0.45 });
      break;

    case 'memoryLoss':
      playTone(ctx, { freq: 440, endFreq: 330, type: 'sine', duration: 0.08, gain: v * 0.35 });
      break;

    case 'yourTurn':
      playTone(ctx, { freq: 587.33, type: 'sine', startOffset: 0, duration: 0.12, gain: v * 0.6 });
      playTone(ctx, { freq: 880, type: 'sine', startOffset: 0.09, duration: 0.22, gain: v * 0.7 });
      break;

    case 'victory':
      playTone(ctx, { freq: 523.25, type: 'triangle', startOffset: 0, duration: 0.15, gain: v * 0.75 });
      playTone(ctx, { freq: 659.25, type: 'triangle', startOffset: 0.11, duration: 0.15, gain: v * 0.75 });
      playTone(ctx, { freq: 783.99, type: 'triangle', startOffset: 0.22, duration: 0.18, gain: v * 0.8 });
      playTone(ctx, { freq: 1046.5, type: 'sine', startOffset: 0.34, duration: 0.42, gain: v * 0.9 });
      break;

    case 'defeat':
      playTone(ctx, { freq: 392, type: 'triangle', startOffset: 0, duration: 0.2, gain: v * 0.65 });
      playTone(ctx, { freq: 349.23, type: 'triangle', startOffset: 0.18, duration: 0.22, gain: v * 0.6 });
      playTone(ctx, { freq: 293.66, type: 'sine', startOffset: 0.38, duration: 0.4, gain: v * 0.55 });
      break;
  }
}
