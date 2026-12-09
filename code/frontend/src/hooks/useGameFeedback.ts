/**
 * Match audio + mobile haptic feedback hook.
 *
 * Subscribes to normalized engine events and turn/game-over state transitions
 * and plays at most one highest-priority synthesized SFX + haptic cue per
 * update batch so multi-event chains stay crisp and never clip.
 */

import { useEffect, useRef } from 'react';
import {
  playGameSound,
  triggerHaptic,
  unlockGameAudio,
  type GameSoundKind,
  type HapticKind,
} from '@/audio/gameSound';
import { normalizeGameEvent } from '@/utils/gameEvents';
import type { GameEvent } from '@/types/game';

interface UseGameFeedbackOptions {
  gameId: string | null;
  events: GameEvent[];
  currentPlayer: number;
  turnCount: number;
  isGameOver: boolean;
  winner: number | null;
  localPlayer?: number;
}

const SOUND_PRIORITY: Record<GameSoundKind, number> = {
  victory: 100,
  defeat: 100,
  securityBreak: 80,
  attack: 70,
  digivolve: 60,
  cardPlay: 50,
  yourTurn: 40,
  memoryGain: 20,
  memoryLoss: 15,
  uiClick: 10,
};

function mapEventToCue(
  rawEvent: GameEvent,
  localPlayer: number,
): { sound: GameSoundKind; haptic?: HapticKind } | null {
  const event = normalizeGameEvent(rawEvent);
  switch (event.type) {
    case 'security_reveal':
      return { sound: 'securityBreak', haptic: 'heavy' };
    case 'attack':
      return { sound: 'attack', haptic: 'heavy' };
    case 'digivolve':
      return { sound: 'digivolve', haptic: 'medium' };
    case 'play':
      return { sound: 'cardPlay', haptic: 'light' };
    case 'memory_change': {
      const delta = event.meta.delta;
      if (typeof delta !== 'number' || delta === 0) return null;
      const favorable = event.player === localPlayer ? delta > 0 : delta < 0;
      return { sound: favorable ? 'memoryGain' : 'memoryLoss' };
    }
    default:
      return null;
  }
}

export function useGameFeedback({
  gameId,
  events,
  currentPlayer,
  turnCount,
  isGameOver,
  winner,
  localPlayer = 1,
}: UseGameFeedbackOptions): void {
  const lastGameIdRef = useRef<string | null>(null);
  const lastEventCountRef = useRef<number>(0);
  const lastMaxSeqRef = useRef<number>(-1);
  const prevPlayerRef = useRef<number | null>(null);
  const prevGameOverRef = useRef<boolean>(false);

  // Unlock browser AudioContext on the first user gesture.
  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onGesture = () => unlockGameAudio();
    window.addEventListener('pointerdown', onGesture, { once: true, passive: true });
    window.addEventListener('keydown', onGesture, { once: true, passive: true });
    return () => {
      window.removeEventListener('pointerdown', onGesture);
      window.removeEventListener('keydown', onGesture);
    };
  }, []);

  // Reset cursors whenever we enter a different match (or clear events on undo).
  useEffect(() => {
    if (gameId !== lastGameIdRef.current) {
      lastGameIdRef.current = gameId;
      lastEventCountRef.current = events.length;
      lastMaxSeqRef.current = events.reduce((max, ev) => Math.max(max, ev.seq ?? -1), -1);
      prevPlayerRef.current = currentPlayer;
      prevGameOverRef.current = isGameOver;
    }
  }, [gameId, events, currentPlayer, isGameOver]);

  // Process newly appended engine events.
  useEffect(() => {
    if (!gameId) return;
    if (events.length < lastEventCountRef.current) {
      // Events were cleared (e.g. undo or game reset) — resync quietly.
      lastEventCountRef.current = events.length;
      lastMaxSeqRef.current = events.reduce((max, ev) => Math.max(max, ev.seq ?? -1), -1);
      return;
    }
    if (events.length === lastEventCountRef.current) return;

    const fresh = events.slice(lastEventCountRef.current);
    lastEventCountRef.current = events.length;

    let best: { sound: GameSoundKind; haptic?: HapticKind } | null = null;
    for (const ev of fresh) {
      if (typeof ev.seq === 'number' && ev.seq <= lastMaxSeqRef.current) {
        continue;
      }
      if (typeof ev.seq === 'number') {
        lastMaxSeqRef.current = ev.seq;
      }
      const cue = mapEventToCue(ev, localPlayer);
      if (cue && (!best || SOUND_PRIORITY[cue.sound] > SOUND_PRIORITY[best.sound])) {
        best = cue;
      }
    }

    if (best) {
      playGameSound(best.sound);
      if (best.haptic) triggerHaptic(best.haptic);
    }
  }, [gameId, events, localPlayer]);

  // Turn handover cue ("Your Turn!").
  useEffect(() => {
    if (!gameId) return;
    const prev = prevPlayerRef.current;
    prevPlayerRef.current = currentPlayer;
    if (prev !== null && prev !== localPlayer && currentPlayer === localPlayer && turnCount > 0 && !isGameOver) {
      playGameSound('yourTurn');
      triggerHaptic('medium');
    }
  }, [gameId, currentPlayer, turnCount, isGameOver, localPlayer]);

  // Victory / Defeat cue.
  useEffect(() => {
    if (!gameId) return;
    const wasOver = prevGameOverRef.current;
    prevGameOverRef.current = isGameOver;
    if (!wasOver && isGameOver) {
      const won = winner === localPlayer;
      playGameSound(won ? 'victory' : 'defeat');
      triggerHaptic('medium');
    }
  }, [gameId, isGameOver, winner, localPlayer]);
}
