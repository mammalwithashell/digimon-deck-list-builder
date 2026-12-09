#!/usr/bin/env node
/**
 * Stage 1 Aegis Replay Trace Extractor
 *
 * Reads EITHER:
 *   1. An internal Aegis `aegis-replay-inputs/1` JSON file (plain or gzip), OR
 *   2. A player/public `.aegis-replay` archive (`format: "aegis-replay"`,
 *      version 1 or 2, plain or gzipped JSON) exported from Aegis / `/replays/public`.
 *
 * Writes an `aegis-normalized-trace/1` JSONL stream consumable by
 * `code/tools/aegis-replay` (Stage 2 Rust RecordingV1 encoder).
 *
 * Usage:
 *   node code/tools/aegis-replay/extract/extract_aegis_trace.mjs <input.json|.aegis-replay> [--out <trace.jsonl>]
 */

import fs from "node:fs";
import zlib from "node:zlib";

const FILLER_MAIN_CARD = "BT1-010";
const FILLER_EGG_CARD = "BT1-001";
const FORBIDDEN_KEYS = new Set(["__proto__", "prototype", "constructor"]);

function parseArgs(argv) {
  let input = null;
  let out = null;
  let deckOverride = null;
  for (let i = 2; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--out" && i + 1 < argv.length) {
      out = argv[++i];
    } else if (arg === "--deck-override" && i + 1 < argv.length) {
      deckOverride = argv[++i];
    } else if (!input) {
      input = arg;
    }
  }
  if (!input) {
    console.error(
      "Usage: extract_aegis_trace.mjs <input.json|.aegis-replay> [--out <trace.jsonl>] [--deck-override <decks.json>]",
    );
    process.exit(2);
  }
  return { input, out, deckOverride };
}

function readReplayJson(filePath) {
  const raw = fs.readFileSync(filePath);
  const isGzip = raw.length >= 2 && raw[0] === 0x1f && raw[1] === 0x8b;
  const text = (isGzip ? zlib.gunzipSync(raw) : raw).toString("utf8");
  return JSON.parse(text);
}

// ── Aegis State Patch Decoder (mirrors packages/shared/src/replays/applyReplayPatch.ts) ──

function isPlainRecord(val) {
  return typeof val === "object" && val !== null && !Array.isArray(val);
}

export function applyReplayPatch(previous, patch) {
  if (!isPlainRecord(patch)) {
    throw new Error("Invalid replay patch");
  }
  if ("r" in patch) return patch.r;
  if (isPlainRecord(patch.o)) {
    if (!isPlainRecord(previous)) throw new Error("Replay patch object mismatch");
    const next = { ...previous };
    for (const [key, child] of Object.entries(patch.o)) {
      if (FORBIDDEN_KEYS.has(key)) throw new Error("Forbidden key in replay patch");
      next[key] = applyReplayPatch(previous[key], child);
    }
    if (Array.isArray(patch.d)) {
      for (const key of patch.d) delete next[key];
    }
    return next;
  }
  if (isPlainRecord(patch.a)) {
    if (!Array.isArray(previous)) throw new Error("Replay patch array mismatch");
    const len = patch.n;
    const next = previous.slice(0, len);
    while (next.length < len) next.push(null);
    for (const [key, child] of Object.entries(patch.a)) {
      const idx = Number(key);
      next[idx] = applyReplayPatch(previous[idx], child);
    }
    return next;
  }
  throw new Error("Unsupported replay patch shape");
}

export function decodeReplayFrames(frames) {
  if (!Array.isArray(frames) || frames.length === 0) {
    throw new Error("Replay contains no frames");
  }
  let state = null;
  return frames.map((frame, idx) => {
    if ("state" in frame) {
      state = frame.state;
    } else if (idx === 0) {
      throw new Error("First replay frame missing full state");
    } else if (frame.patch !== undefined) {
      state = applyReplayPatch(state, frame.patch);
    }
    return {
      atMs: frame.atMs ?? 0,
      events: Array.isArray(frame.events) ? frame.events : [],
      state,
    };
  });
}

// ── Stage 1A: Internal Input Logs (`aegis-replay-inputs/1`) ──────────────

function normalizeInputRecord(record) {
  const [seat0, seat1] = record.seats ?? [];
  if (!seat0?.deck || !seat1?.deck) {
    throw new Error("ReplayRecord missing seats[0..1].deck");
  }

  const lines = [];
  lines.push({
    type: "match_start",
    format: "aegis-normalized-trace/1",
    match_id: record.matchId ?? "unknown",
    timestamp: new Date().toISOString(),
    first_player: typeof record.firstSeat === "number" ? record.firstSeat : 0,
    is_ai: Boolean(seat0.bot || seat1.bot),
    p0_deck_post_shuffle: seat0.deck.mainDeck ?? [],
    p1_deck_post_shuffle: seat1.deck.mainDeck ?? [],
    p0_egg_deck: seat0.deck.eggDeck ?? [],
    p1_egg_deck: seat1.deck.eggDeck ?? [],
  });

  let seq = 0;
  for (const item of record.inputs ?? []) {
    if (item.kind !== "intent") continue;
    if (item.ok === false) continue;
    lines.push({
      type: "intent",
      seq: seq++,
      seat: item.seat,
      intent: item.intent,
      resolved_ids: {},
    });
  }

  lines.push({
    type: "match_end",
    winner: null,
    total_turns: 0,
    reason: "extracted_from_aegis_inputs",
  });

  return lines;
}

// ── Stage 1B: Public / Exported `.aegis-replay` Archives (`format: "aegis-replay"`) ──

function collectEntityMapFromState(state, outMap) {
  if (!state?.players) return;
  for (const p of state.players) {
    for (const c of p.hand ?? []) {
      if (c?.instanceId && c?.cardId) outMap.set(c.instanceId, c.cardId);
    }
    for (const c of p.trash ?? []) {
      if (c?.instanceId && c?.cardId) outMap.set(c.instanceId, c.cardId);
    }
    for (const c of p.delayZone ?? []) {
      if (c?.instanceId && c?.cardId) outMap.set(c.instanceId, c.cardId);
    }
    if (p.resolvingOption?.instanceId && p.resolvingOption?.cardId) {
      outMap.set(p.resolvingOption.instanceId, p.resolvingOption.cardId);
    }
    const perms = [...(p.battleArea ?? []), ...(p.breeding ? [p.breeding] : [])];
    for (const perm of perms) {
      if (!perm) continue;
      if (perm.permanentId && perm.topCard?.cardId) {
        outMap.set(perm.permanentId, perm.topCard.cardId);
      }
      if (perm.topCard?.instanceId && perm.topCard?.cardId) {
        outMap.set(perm.topCard.instanceId, perm.topCard.cardId);
      }
      for (const s of perm.stack ?? []) {
        if (s?.instanceId && s?.cardId) outMap.set(s.instanceId, s.cardId);
      }
      for (const l of perm.linked ?? []) {
        if (l?.instanceId && l?.cardId) outMap.set(l.instanceId, l.cardId);
      }
    }
  }
}

function multisetSubtract(pool, used) {
  const counts = new Map();
  for (const cid of pool) {
    if (!cid) continue;
    counts.set(cid, (counts.get(cid) ?? 0) + 1);
  }
  for (const cid of used) {
    if (!cid) continue;
    const prev = counts.get(cid) ?? 0;
    if (prev > 0) counts.set(cid, prev - 1);
  }
  const rest = [];
  for (const [cid, count] of counts.entries()) {
    for (let i = 0; i < count; i++) rest.push(cid);
  }
  return rest;
}

/**
 * Reconstruct the canonical `RecordingV1` top-first (`index 0 = first drawn`)
 * post-mulligan deck vector (`[hand0..hand4, sec4..sec0, draws_in_order..., bottom...]`)
 * matching `ReplaySession` (`runners/replay.rs`), which reverses the list before
 * feeding `Game::new_with_ordered_decks`:
 *   1. `draw_many(5)` pops `hand[0..4]` from index 0..4
 *   2. `setup_security(5)` pops index 5..9 and pushes via `put_on_security_top`
 *      (index 5 -> bottom `sec4`, ..., index 9 -> top `sec0`)
 *   3. Turn 1 Draw & search reveals pop index 10+ in chronological order.
 */
function buildGlobalEntityMap(frames) {
  const map = new Map();
  for (const f of frames) {
    collectEntityMapFromState(f.state, map);
    for (const ev of f.events ?? []) {
      if (ev.instanceId && ev.cardId) map.set(ev.instanceId, ev.cardId);
      if (ev.sourceInstanceId && ev.sourceCardId) map.set(ev.sourceInstanceId, ev.sourceCardId);
      if (
        Array.isArray(ev.instanceIds) &&
        Array.isArray(ev.cardIds) &&
        ev.instanceIds.length === ev.cardIds.length
      ) {
        for (let i = 0; i < ev.instanceIds.length; i++) {
          if (ev.instanceIds[i] && ev.cardIds[i]) map.set(ev.instanceIds[i], ev.cardIds[i]);
        }
      }
      for (const arr of [ev.deletedPermanents, ev.returnedPermanents, ev.trashedPermanents]) {
        for (const item of arr ?? []) {
          if (item?.instanceId && item?.cardId) map.set(item.instanceId, item.cardId);
        }
      }
    }
  }
  return map;
}

function buildOrderedDecks(frames, replayDecks, postMulliganFrameIdx, deckOverrides = null) {
  const startState = frames[postMulliganFrameIdx].state;
  const globalEntityMap = buildGlobalEntityMap(frames);
  const result = {
    main: [[], []],
    eggs: [[], []],
    partial: false,
  };

  for (let seat = 0; seat < 2; seat++) {
    const startPlayer = startState.players?.[seat] ?? {};
    const openingHand = (startPlayer.hand ?? [])
      .map((c) => c?.cardId ?? (c?.instanceId ? globalEntityMap.get(c.instanceId) : undefined))
      .filter((cid) => typeof cid === "string" && cid.length > 0);
    const secCount = Math.max(5, Number(startPlayer.securityCount ?? 5));

    // Track chronological security checks (initial stack), draws/reveals, and hatched eggs
    const openingSecurity = new Array(secCount).fill(null);
    // Simulated security stack (index 0 = top, end = bottom) so initial security slots
    // remain accurately mapped even after <Recovery +N>, face-up bottom placements, etc.
    const secStack = Array.from({ length: secCount }, (_, initIdx) => ({ kind: "init", initIdx }));
    const drawsAndReveals = [];
    const eggsHatched = [];
    const seenHandInstIds = new Set((startPlayer.hand ?? []).map((c) => c?.instanceId).filter(Boolean));
    const seenDeckDrawInstIds = new Set();
    const pendingRevealedCards = new Map();
    const activeEffDescStack = [];
    let securityOrderLost = false;

    const consumeRevealedBudget = (cid) => {
      const rem = pendingRevealedCards.get(cid) ?? 0;
      if (rem > 0) {
        pendingRevealedCards.set(cid, rem - 1);
        return true;
      }
      return false;
    };

    let prevPlayer = startPlayer;
    for (let fIdx = postMulliganFrameIdx + 1; fIdx < frames.length; fIdx++) {
      const f = frames[fIdx];
      const curPlayer = f.state?.players?.[seat] ?? {};
      const events = f.events ?? [];

      // Collect card IDs newly entering hand on this frame in order
      const newHandCards = [];
      const newHandByInst = new Map();
      for (const c of curPlayer.hand ?? []) {
        if (c?.instanceId && !seenHandInstIds.has(c.instanceId)) {
          seenHandInstIds.add(c.instanceId);
          const cid = c.cardId ?? globalEntityMap.get(c.instanceId);
          if (cid) {
            newHandCards.push({ instanceId: c.instanceId, cardId: cid });
            newHandByInst.set(c.instanceId, cid);
          }
        }
      }

      // Check reveals and non-deck sources to hand first
      const frameRevealed = [];
      const nonDeckHandInsts = new Set();
      let nonDeckHandCountFromEvents = 0;
      let hasExplicitDeckMove = false;
      const recoverySeat = events.find((e) => e.kind === "securityRecovered")?.seat;
      const frameTurnSeat = f.state?.turnSeat ?? prevPlayer?.turnSeat;
      for (const ev of events) {
        if (ev.kind === "effectTriggered") {
          activeEffDescStack.push(ev.description ?? "");
        }
        if (ev.kind === "effectResolved") {
          pendingRevealedCards.clear();
          const resolvedDesc = activeEffDescStack.length > 0 ? activeEffDescStack.pop() : "";
          if (ev.seat === seat && /shuffle your security/i.test(resolvedDesc)) {
            securityOrderLost = true;
          }
        }
        if (ev.kind === "hatched" && ev.seat === seat && ev.cardId) {
          eggsHatched.push(ev.cardId);
        }
        if (ev.kind === "securityRevealed" && ev.seat === seat && ev.revealedCardId && !securityOrderLost) {
          const popped = secStack.shift();
          if (popped?.kind === "init") {
            openingSecurity[popped.initIdx] = ev.revealedCardId;
          }
        }
        if (
          ev.kind === "cardsMoved" &&
          ev.from === "security" &&
          !ev.fromSecurityCheck &&
          (ev.fromSeat ?? ev.seat) === seat &&
          !securityOrderLost
        ) {
          const curEffDesc = activeEffDescStack.at(-1) ?? "";
          const instIds = ev.instanceIds ?? [];
          const cardIds = ev.cardIds ?? [];
          const moveCount = Math.max(instIds.length, cardIds.length);
          const isOrderBreaking =
            /look at your security|search your security|shuffle your security|any 1 card from[^.]{0,30}security|(?:trash|add|return|remove)[^.]{0,40}\btop\s+or\s+bottom\b[^.]{0,30}\bsecurity\b/i.test(
              curEffDesc,
            );
          const isBottomSec =
            !/(?:trash|add|return|remove)[^.]{0,40}\btop\s+or\s+bottom\b/i.test(curEffDesc) &&
            /(?:trash|add|return|remove)[^.]{0,40}\bbottom\b[^.]{0,30}\bsecurity\b/i.test(curEffDesc);
          for (let m = 0; m < moveCount; m++) {
            const instId = instIds[m];
            if (instId) {
              const pushedIdx = secStack.findIndex((s) => s.kind === "pushed" && s.instanceId === instId);
              if (pushedIdx >= 0) {
                secStack.splice(pushedIdx, 1);
                continue;
              }
            }
            if (isOrderBreaking) {
              securityOrderLost = true;
              break;
            }
            if (
              ev.to === "trash" ||
              ev.to === "hand" ||
              ev.to === "deckBottom" ||
              ev.to === "battleArea"
            ) {
              const popped = isBottomSec ? secStack.pop() : secStack.shift();
              if (popped?.kind === "init") {
                const cid =
                  cardIds[m] ??
                  (instId
                    ? newHandByInst.get(instId) ??
                      (curPlayer.hand ?? []).find((c) => c?.instanceId === instId)?.cardId ??
                      (curPlayer.trash ?? []).find((c) => c?.instanceId === instId)?.cardId ??
                      globalEntityMap.get(instId)
                    : undefined);
                if (cid) openingSecurity[popped.initIdx] = cid;
              }
            }
          }
        }
        if (
          ev.kind === "cardsMoved" &&
          ev.to === "security" &&
          (ev.toSeat ?? ev.fromSeat ?? ev.seat ?? recoverySeat ?? frameTurnSeat) === seat &&
          !securityOrderLost
        ) {
          const curEffDesc = activeEffDescStack.at(-1) ?? "";
          if (/\btop\s+or\s+bottom\b[^.]{0,30}\bsecurity\b/i.test(curEffDesc)) {
            securityOrderLost = true;
          } else {
            const isBottomPush =
              /(?:\bas\s+(?:the|your|their)\s+bottom\s+security\b|\bas\s+bottom\s+security\b|\bbottom\s+of\s+(?:your|their)\s+security\b)/i.test(
                curEffDesc,
              );
            const instIds = ev.instanceIds ?? [];
            const moveCount = Math.max(instIds.length, (ev.cardIds ?? []).length, 1);
            for (let m = 0; m < moveCount; m++) {
              const entry = { kind: "pushed", instanceId: instIds[m] ?? null };
              if (isBottomPush) secStack.push(entry);
              else secStack.unshift(entry);
            }
          }
        }
        if (ev.kind === "cardRevealed" && ev.seat === seat && ev.cardId) {
          // Only record reveals coming from the deck; Aegis also emits `cardRevealed`
          // for cards revealed in hand (e.g. BT26-091), which resolve within an effect
          // without any `cardsMoved(from=deck)` other than normal Turn/evo draws.
          let isNonDeckReveal = (ev.from && ev.from !== "deck") || (ev.zone && ev.zone !== "deck");
          if (!isNonDeckReveal && !ev.from && !ev.zone) {
            let sawNonDrawDeckMove = false;
            let sawNonDeckMove = false;
            let lookDepth = 0;
            for (let k = fIdx; k < Math.min(frames.length, fIdx + 10); k++) {
              const fevs = frames[k].events ?? [];
              let endedEffect = false;
              for (const nev of fevs) {
                if (k > fIdx && nev.kind === "effectTriggered") {
                  lookDepth++;
                } else if (k > fIdx && nev.kind === "effectResolved") {
                  if (lookDepth === 0) {
                    endedEffect = true;
                  } else {
                    lookDepth--;
                  }
                } else if (nev.kind === "cardsMoved" && (nev.fromSeat ?? nev.seat ?? seat) === seat) {
                  if (nev.from === "deck") {
                    if (
                      nev.handAddition !== "draw" &&
                      (nev.to !== "hand" ||
                        nev.handAddition === "transfer" ||
                        nev.handAddition === "staging" ||
                        (nev.cardIds && nev.cardIds.length > 0))
                    ) {
                      sawNonDrawDeckMove = true;
                    }
                  } else if (nev.from && nev.from !== "deck" && lookDepth === 0) {
                    sawNonDeckMove = true;
                  }
                }
              }
              if (sawNonDrawDeckMove || endedEffect || (k > fIdx && sawNonDeckMove)) break;
            }
            if (!sawNonDrawDeckMove) isNonDeckReveal = true;
          }
          if (!isNonDeckReveal) {
            if (ev.instanceId && seenDeckDrawInstIds.has(ev.instanceId)) {
              pendingRevealedCards.set(ev.cardId, (pendingRevealedCards.get(ev.cardId) ?? 0) + 1);
            } else {
              frameRevealed.push(ev.cardId);
            }
          }
        }
        if (ev.kind === "cardsMoved" && (ev.toSeat ?? ev.seat) === seat && ev.to === "hand") {
          if (ev.from && ev.from !== "deck") {
            const ids = ev.instanceIds ?? [];
            for (const instId of ids) nonDeckHandInsts.add(instId);
            nonDeckHandCountFromEvents += Math.max(ids.length, (ev.cardIds ?? []).length);
          } else if (ev.from === "deck") {
            hasExplicitDeckMove = true;
          }
        }
        if (
          ev.kind === "cardsMoved" &&
          ev.from === "deck" &&
          (ev.fromSeat ?? ev.seat) === seat &&
          ev.to === "trash"
        ) {
          hasExplicitDeckMove = true;
        }
        if (
          ev.kind === "cardsMoved" &&
          (ev.to === "deckBottom" || ev.to === "deckTop" || ev.to === "deck") &&
          (ev.toSeat ?? ev.fromSeat ?? ev.seat) === seat
        ) {
          for (const instId of ev.instanceIds ?? []) {
            if (instId) seenDeckDrawInstIds.add(instId);
          }
          if (ev.from === "deck") {
            for (const cid of ev.cardIds ?? []) {
              if (cid) consumeRevealedBudget(cid);
            }
          }
        }
        if (
          ev.kind === "cardsMoved" &&
          ev.from === "deck" &&
          (ev.fromSeat ?? ev.seat ?? (ev.to === "security" ? recoverySeat ?? frameTurnSeat : undefined)) === seat &&
          (ev.to === "battleArea" || ev.to === "digivolutionCards" || ev.to === "security")
        ) {
          const moveCount = Math.max(
            (ev.instanceIds ?? []).length,
            (ev.cardIds ?? []).length,
            Number(ev.deckToUnder?.count ?? 0),
            ev.to === "security" ? 1 : 0,
          );
          if (Array.isArray(ev.cardIds) && ev.cardIds.length > 0) {
            const instIds = ev.instanceIds ?? [];
            for (let m = 0; m < ev.cardIds.length; m++) {
              const instId = instIds[m];
              if (instId) {
                if (seenDeckDrawInstIds.has(instId)) continue;
                seenDeckDrawInstIds.add(instId);
              }
              const cid = ev.cardIds[m];
              if (cid && !consumeRevealedBudget(cid)) drawsAndReveals.push(cid);
            }
          } else {
            const instIds = ev.instanceIds ?? [];
            for (let m = 0; m < moveCount; m++) {
              const instId = instIds[m];
              if (instId) {
                if (seenDeckDrawInstIds.has(instId)) continue;
                seenDeckDrawInstIds.add(instId);
              }
              const resolvedCid = instId ? globalEntityMap.get(instId) : undefined;
              if (resolvedCid) {
                if (!consumeRevealedBudget(resolvedCid)) {
                  drawsAndReveals.push(resolvedCid);
                }
                continue;
              }
              // Consume one revealed budget if currently inside a reveal effect (e.g. ST23-06
              // placing a revealed card face-down under a Tamer), else reserve an unknown top-deck slot.
              let matchedBudget = false;
              for (const [k, rem] of pendingRevealedCards.entries()) {
                if (rem > 0) {
                  pendingRevealedCards.set(k, rem - 1);
                  matchedBudget = true;
                  break;
                }
              }
              if (!matchedBudget) {
                drawsAndReveals.push("__UNKNOWN_DECK_SLOT__");
              }
            }
          }
        }
      }

      // Also inspect 1 frame ahead for lagged cardsMoved(from != deck, to = hand), e.g. security->hand
      const deckDeltaThisFrame =
        typeof prevPlayer.deckCount === "number" && typeof curPlayer.deckCount === "number"
          ? prevPlayer.deckCount - curPlayer.deckCount
          : null;
      const nextDeckDelta =
        fIdx + 1 < frames.length &&
        typeof curPlayer.deckCount === "number" &&
        typeof frames[fIdx + 1].state?.players?.[seat]?.deckCount === "number"
          ? curPlayer.deckCount - frames[fIdx + 1].state.players[seat].deckCount
          : null;
      if (newHandCards.length > 0 && (deckDeltaThisFrame === 0 || deckDeltaThisFrame === null) && (nextDeckDelta === 0 || nextDeckDelta === null)) {
        for (const nev of frames[fIdx + 1]?.events ?? []) {
          if (nev.kind === "cardsMoved" && (nev.toSeat ?? nev.seat) === seat && nev.to === "hand" && nev.from && nev.from !== "deck") {
            const ids = nev.instanceIds ?? [];
            for (const instId of ids) nonDeckHandInsts.add(instId);
            nonDeckHandCountFromEvents += Math.max(ids.length, (nev.cardIds ?? []).length);
          }
        }
      }

      if (frameRevealed.length > 0) {
        for (const cid of frameRevealed) {
          drawsAndReveals.push(cid);
          pendingRevealedCards.set(cid, (pendingRevealedCards.get(cid) ?? 0) + 1);
        }
      }

      // Capture draws visible in hand state diff (including Draw phase and digivolve draws
      // where Aegis emits cardsMoved on the next frame or omits it completely).
      let capturedHandFromDeckInFrame = 0;
      let skippedNonDeckRemaining = nonDeckHandInsts.size === 0 ? nonDeckHandCountFromEvents : 0;
      for (const hc of newHandCards) {
        if (nonDeckHandInsts.has(hc.instanceId) || seenDeckDrawInstIds.has(hc.instanceId)) {
          continue;
        }
        if (skippedNonDeckRemaining > 0) {
          skippedNonDeckRemaining--;
          seenDeckDrawInstIds.add(hc.instanceId);
          continue;
        }
        seenDeckDrawInstIds.add(hc.instanceId);
        capturedHandFromDeckInFrame++;
        if (!consumeRevealedBudget(hc.cardId)) {
          drawsAndReveals.push(hc.cardId);
        }
      }

      if (hasExplicitDeckMove && frameRevealed.length === 0) {
        let handMovesAlreadyCaptured = capturedHandFromDeckInFrame;
        for (const ev of events) {
          if (
            ev.kind === "cardsMoved" &&
            ev.from === "deck" &&
            (ev.fromSeat ?? ev.seat) === seat &&
            (ev.to === "hand" || ev.to === "trash")
          ) {
            if (ev.to === "trash") {
              const cardIds = ev.cardIds ?? [];
              const instIds = ev.instanceIds ?? [];
              const count = Math.max(cardIds.length, instIds.length);
              for (let idx = 0; idx < count; idx++) {
                const instId = instIds[idx];
                if (instId) {
                  if (seenDeckDrawInstIds.has(instId)) continue;
                  seenDeckDrawInstIds.add(instId);
                }
                const cid = cardIds[idx] ?? (instId ? globalEntityMap.get(instId) : undefined);
                if (cid) {
                  if (!consumeRevealedBudget(cid)) drawsAndReveals.push(cid);
                } else {
                  drawsAndReveals.push("__UNKNOWN_DECK_SLOT__");
                }
              }
            } else if (ev.to === "hand") {
              // Avoid double-counting cards already added via `newHandCards` above.
              const cardIds = ev.cardIds ?? [];
              const instIds = ev.instanceIds ?? [];
              const skip = Math.min(handMovesAlreadyCaptured, Math.max(cardIds.length, instIds.length));
              handMovesAlreadyCaptured -= skip;
              for (let idx = 0; idx < cardIds.length; idx++) {
                const instId = instIds[idx];
                if (instId) {
                  if (seenDeckDrawInstIds.has(instId)) continue;
                  seenDeckDrawInstIds.add(instId);
                }
                if (idx < skip) continue;
                const cid = cardIds[idx];
                if (cid && !consumeRevealedBudget(cid)) drawsAndReveals.push(cid);
              }
              let remSkip = Math.max(0, skip - cardIds.length);
              for (let idx = cardIds.length; idx < instIds.length; idx++) {
                const instId = instIds[idx];
                if (seenDeckDrawInstIds.has(instId)) continue;
                seenDeckDrawInstIds.add(instId);
                if (remSkip > 0) {
                  remSkip--;
                  continue;
                }
                const cid = newHandByInst.get(instId) ?? globalEntityMap.get(instId);
                if (cid) {
                  if (!consumeRevealedBudget(cid)) drawsAndReveals.push(cid);
                } else {
                  drawsAndReveals.push("__UNKNOWN_DECK_SLOT__");
                }
              }
            }
          }
        }
      }

      prevPlayer = curPlayer;
    }

    const rawDeck = replayDecks?.[seat];
    const overrideDeck = deckOverrides?.[seat];
    const rawMain = Array.isArray(rawDeck?.mainDeck) ? [...rawDeck.mainDeck] : [];
    const rawEggs = Array.isArray(rawDeck?.eggDeck) ? [...rawDeck.eggDeck] : [];
    const mainPool =
      rawMain.length >= 50
        ? rawMain
        : Array.isArray(overrideDeck?.mainDeck) && overrideDeck.mainDeck.length >= 50
          ? [...overrideDeck.mainDeck]
          : rawMain;
    const eggPool =
      rawEggs.length >= 4
        ? rawEggs
        : Array.isArray(overrideDeck?.eggDeck) && overrideDeck.eggDeck.length >= 4
          ? [...overrideDeck.eggDeck]
          : rawEggs;
    if (rawMain.length < 50 && !(Array.isArray(overrideDeck?.mainDeck) && overrideDeck.mainDeck.length >= 50)) {
      result.partial = true;
    }

    const maxDrawsSlots = Math.max(0, Math.max(50, mainPool.length) - 5 - secCount);
    const boundedDraws = drawsAndReveals.slice(0, maxDrawsSlots);

    const realMainUsed = [
      ...openingHand,
      ...openingSecurity.filter(Boolean),
      ...boundedDraws,
    ].filter((c) => c !== "__UNKNOWN_DECK_SLOT__");
    const unusedMain = multisetSubtract(mainPool, realMainUsed);

    const filler = () => unusedMain.shift() ?? FILLER_MAIN_CARD;

    while (openingHand.length < 5) openingHand.push(filler());
    const secTopFirst = [];
    for (let s = 0; s < secCount; s++) {
      secTopFirst.push(openingSecurity[s] ?? filler());
    }

    // Replace unknown deck slots (e.g. face-down under Tamer or <Recovery +1>) in order
    const resolvedDrawsAndReveals = boundedDraws.map((c) =>
      c === "__UNKNOWN_DECK_SLOT__" ? filler() : c,
    );

    // Top-first RecordingV1 orientation: [hand0..4, secBottom..secTop, draws..., bottom...]
    const orderedTopSection = [
      ...openingHand.slice(0, 5),
      ...[...secTopFirst].reverse(),
      ...resolvedDrawsAndReveals,
    ];
    const targetMainTotal = Math.max(50, mainPool.length, unusedMain.length + orderedTopSection.length);
    const tailNeeded = Math.max(0, targetMainTotal - orderedTopSection.length);
    const bottomTail = [];
    for (let t = 0; t < tailNeeded; t++) {
      bottomTail.push(unusedMain.shift() ?? FILLER_MAIN_CARD);
    }
    // Preserve any surplus pool items if pool > 50
    while (unusedMain.length > 0) bottomTail.push(unusedMain.shift());

    result.main[seat] = [...orderedTopSection, ...bottomTail];

    const unusedEggs = multisetSubtract(eggPool, eggsHatched);
    while (eggsHatched.length + unusedEggs.length < 4) unusedEggs.push(FILLER_EGG_CARD);
    result.eggs[seat] = [...eggsHatched, ...unusedEggs];
  }

  return result;
}

function findCardId(entityMap, state, entityId) {
  if (!entityId) return undefined;
  if (entityMap.has(entityId)) return entityMap.get(entityId);
  const tmp = new Map();
  collectEntityMapFromState(state, tmp);
  return tmp.get(entityId);
}

function normalizeArchiveReplay(record, deckOverrides = null) {
  const frames = decodeReplayFrames(record.frames);
  // First post-mulligan frame (once turn >= 1 has started, before draws)
  let postMulliganIdx = frames.findIndex((f) => (f.state?.turnCount ?? 0) >= 1);
  if (postMulliganIdx < 0) postMulliganIdx = 0;

  const firstSeat =
    frames.find((f) => f.events?.some((e) => e.kind === "matchStarted"))?.events?.find(
      (e) => e.kind === "matchStarted",
    )?.firstSeat ??
    frames[postMulliganIdx].state?.turnSeat ??
    0;

  const { main, eggs, partial } = buildOrderedDecks(frames, record.decks ?? [], postMulliganIdx, deckOverrides);

  const lines = [];
  lines.push({
    type: "match_start",
    format: "aegis-normalized-trace/1",
    match_id: record.id ?? frames[0].state?.matchId ?? "unknown",
    timestamp: new Date(record.startedAt ?? Date.now()).toISOString(),
    first_player: firstSeat,
    is_ai: record.mode === "bot",
    p0_deck_post_shuffle: main[0],
    p1_deck_post_shuffle: main[1],
    p0_egg_deck: eggs[0],
    p1_egg_deck: eggs[1],
    is_partial: partial,
  });

  let seq = 0;
  const pushIntent = (seat, intent, extra = {}) => {
    lines.push({
      type: "intent",
      seq: seq++,
      seat,
      intent,
      resolved_ids: extra.resolved_ids ?? {},
      ...(extra.memory_before !== undefined ? { memory_before: extra.memory_before } : {}),
      ...(extra.resolved_card_id ? { resolved_card_id: extra.resolved_card_id } : {}),
      ...(extra.resolved_target_card_id ? { resolved_target_card_id: extra.resolved_target_card_id } : {}),
      ...(extra.from_zone ? { from_zone: extra.from_zone } : {}),
      ...(typeof extra.paid_cost === "number" ? { paid_cost: extra.paid_cost } : {}),
      ...(typeof extra.trashed_security_seat === "number"
        ? { trashed_security_seat: extra.trashed_security_seat }
        : {}),
      ...(typeof extra.de_digivolve_count === "number"
        ? { de_digivolve_count: extra.de_digivolve_count }
        : {}),
      ...(Array.isArray(extra.trashed_card_ids) && extra.trashed_card_ids.length > 0
        ? { trashed_card_ids: extra.trashed_card_ids }
        : {}),
    });
  };

  // Both seats already have their post-mulligan hands dealt in ordered decks
  pushIntent(firstSeat, { type: "mulligan", keep: true });
  pushIntent(1 - firstSeat, { type: "mulligan", keep: true });

  const entityMap = new Map();
  collectEntityMapFromState(frames[postMulliganIdx].state, entityMap);

  let effectDepth = 0;
  const effectSeatStack = [];
  const effectKeyStack = [];
  const effectTimingStack = [];
  const effectSourcePermStack = [];
  const effectSourceInstStack = [];
  const effectTargetPermsStack = [];
  const effectPlayedPermsStack = [];
  const effectDescStack = [];
  const effectRevealedCardsStack = [];
  const effectRevealedAccountedStack = [];
  const effectPendingSecDeclineStack = [];
  const normalizeClauseText = (s) =>
    (s ?? "").replace(/\s+/g, " ").replace(/[＜＞<>]/g, "").trim().toLowerCase();
  const findBulletOptionIndex = (description, clause) => {
    if (!description || !clause) return -1;
    const parts = description.split(/\n?\s*[・•]\s*/).slice(1);
    const nc = normalizeClauseText(clause);
    if (!nc || parts.length === 0) return -1;
    return parts.findIndex((p) => {
      const np = normalizeClauseText(p);
      return np === nc || np.includes(nc) || nc.includes(np);
    });
  };
  let pendingEffectOptionChoice = null;
  let currentAttack = null;
  let lastBattleWasEffectBattle = false;
  let pendingPreEffPlayMats = [];
  // Pre-cost Tamer source-trash (`before_pay_cost`, e.g. ST23-03 / BT25-090 / BT25-087):
  // Aegis emits `cardsMoved(digivolutionCards->trash)` at effectDepth===0 on the frame
  // BEFORE `digivolved`/`cardPlayed`, whereas digimon-engine prompts for the cost-reduction
  // accept + Tamer target AFTER the digivolve/playCard action is declared.
  let pendingPreCostSourceTrashes = [];
  const flushPreCostSourceTrashes = (actionSeat) => {
    if (pendingPreCostSourceTrashes.length === 0) return;
    const items = pendingPreCostSourceTrashes;
    pendingPreCostSourceTrashes = [];
    for (const item of items) {
      if (item.seat !== actionSeat) continue;
      if (item.sourceCardId) {
        pushIntent(
          item.seat,
          {
            type: "respondDecision",
            decisionId: `precost-opt-${seq}`,
            response: { kind: "optional", accept: true },
          },
          { resolved_card_id: item.sourceCardId },
        );
      }
      if (item.hostPid && item.hostCid) {
        pushIntent(
          item.seat,
          {
            type: "respondDecision",
            decisionId: `precost-src-${seq}`,
            response: { kind: "chooseTargets", instanceIds: [item.hostPid] },
          },
          { resolved_ids: { [item.hostPid]: item.hostCid }, resolved_card_id: item.hostCid },
        );
      }
    }
  };
  let breedingActionTakenThisTurn = false;
  let lastTurnCount = frames[postMulliganIdx].state?.turnCount ?? 1;
  let lastPhase = frames[postMulliganIdx].state?.phase ?? "Breeding";

  for (let fIdx = postMulliganIdx; fIdx < frames.length; fIdx++) {
    const prevState = fIdx > 0 ? frames[fIdx - 1].state : frames[fIdx].state;
    const curState = frames[fIdx].state;

    const events = frames[fIdx].events ?? [];
    const activeTurnSeat = prevState?.turnSeat ?? curState?.turnSeat ?? 0;
    // Aegis memory is always from activeTurnSeat's perspective; RecordingV1 and
    // digimon-engine use Seat 0's (my_player_id: 0) perspective.
    const rawMemBefore = prevState?.memory;
    const memBefore =
      typeof rawMemBefore === "number"
        ? activeTurnSeat === 1
          ? -rawMemBefore
          : rawMemBefore
        : undefined;

    // Group any cardRevealed inside an effect on this frame
    const revealedThisFrame = [];

    // Tokens cease to exist rather than entering security/deck/hand/trash, so Aegis
    // omits cardsMoved(from="battleArea") when an effect targets a Token (e.g. EX8-028
    // placing a sourceless Digimon as bottom security). Detect vanished Tokens by state diff.
    if (effectDepth > 0 && !events.some((e) => e.kind === "cardsMoved" && e.from === "battleArea")) {
      const alreadySelected = effectTargetPermsStack.at(-1);
      const effSeat = effectSeatStack.at(-1) ?? activeTurnSeat;
      for (let s = 0; s < 2; s++) {
        const curPids = new Set((curState?.players?.[s]?.battleArea ?? []).map((p) => p?.permanentId));
        for (const p of prevState?.players?.[s]?.battleArea ?? []) {
          const pid = p?.permanentId;
          const cid = p?.topCard?.cardId;
          if (
            pid &&
            cid &&
            !curPids.has(pid) &&
            (p.isToken || /^TOKEN[-_]/i.test(cid)) &&
            !(alreadySelected && alreadySelected.has(pid))
          ) {
            if (alreadySelected) alreadySelected.add(pid);
            pushIntent(
              effSeat,
              {
                type: "respondDecision",
                decisionId: `tok-tgt-${seq}`,
                response: { kind: "chooseTargets", instanceIds: [pid] },
              },
              { resolved_ids: { [pid]: cid }, resolved_card_id: cid },
            );
          }
        }
      }
    }

    for (let eIdx = 0; eIdx < events.length; eIdx++) {
      const ev = events[eIdx];
      const kind = ev.kind;

      if (kind === "phaseChanged") {
        pendingPreCostSourceTrashes = [];
        pendingPreEffPlayMats = [];
        pendingEffectOptionChoice = null;
        currentAttack = null;
        lastBattleWasEffectBattle = false;
        if (ev.turnCount !== lastTurnCount) {
          breedingActionTakenThisTurn = false;
          lastTurnCount = ev.turnCount;
        }
        // In digimon-engine, BOTH hatchEgg and moveFromBreeding auto-transition
        // Breeding -> Main (and turns with a non-movable egg auto-skip Breeding).
        if (lastPhase === "Breeding" && ev.phase === "Main" && !breedingActionTakenThisTurn) {
          pushIntent(
            ev.turnSeat ?? activeTurnSeat,
            { type: "endPhase", phase: "Breeding" },
            { memory_before: memBefore },
          );
        }
        lastPhase = ev.phase;
        continue;
      }

      if (kind === "turnEnded") {
        pendingPreCostSourceTrashes = [];
        pendingEffectOptionChoice = null;
        currentAttack = null;
        lastBattleWasEffectBattle = false;
        // Note: when a player clicks End Turn manually at memory >= 0, Aegis often
        // updates prevState.memory to -3 before emitting turnEnded. Let Stage 2 read
        // pre-PASS memory directly from the engine so ActionRow::memory matches.
        pushIntent(
          ev.endingSeat ?? activeTurnSeat,
          { type: "endPhase", phase: "End" },
        );
        continue;
      }

      if (kind === "hatched") {
        if (ev.permanentId && ev.cardId) entityMap.set(ev.permanentId, ev.cardId);
        if (effectDepth === 0) {
          breedingActionTakenThisTurn = true;
          pushIntent(ev.seat, { type: "hatchEgg" }, { memory_before: memBefore, resolved_card_id: ev.cardId });
        }
        continue;
      }

      if (kind === "movedFromBreeding") {
        if (ev.permanentId && ev.cardId) entityMap.set(ev.permanentId, ev.cardId);
        if (effectDepth === 0) {
          breedingActionTakenThisTurn = true;
          pushIntent(
            ev.seat,
            { type: "moveFromBreeding", permanentId: ev.permanentId },
            { memory_before: memBefore, resolved_card_id: ev.cardId },
          );
        }
        continue;
      }

      if (kind === "effectOptionChosen" && ev.clause) {
        if (effectDepth > 0) {
          const idx = findBulletOptionIndex(effectDescStack.at(-1) ?? "", ev.clause);
          if (idx >= 0) {
            pushIntent(
              ev.seat ?? effectSeatStack.at(-1) ?? activeTurnSeat,
              {
                type: "respondDecision",
                decisionId: `opt-${seq}`,
                response: { kind: "chooseOption", optionIndex: idx },
              },
              { resolved_card_id: ev.sourceCardId },
            );
          }
        } else {
          // Aegis emits effectOptionChosen 1 frame before effectTriggered for modal
          // "Activate 1 of the effects below:" triggers (e.g. BT17-015, BT27-087).
          let desc = null;
          for (let k = fIdx; k < Math.min(frames.length, fIdx + 4); k++) {
            const tr = (frames[k].events ?? []).find(
              (e) => e.kind === "effectTriggered" && e.sourceCardId === ev.sourceCardId,
            );
            if (tr?.description) {
              desc = tr.description;
              break;
            }
          }
          const idx = findBulletOptionIndex(desc, ev.clause);
          if (idx >= 0) {
            pendingEffectOptionChoice = {
              seat: ev.seat ?? activeTurnSeat,
              sourceCardId: ev.sourceCardId,
              optionIndex: idx,
            };
          }
        }
        continue;
      }

      if (kind === "effectTriggered") {
        const preDepth = effectDepth;
        const parentSourcePerm = effectSourcePermStack.at(-1) ?? null;
        const parentTargetPerms = effectTargetPermsStack.at(-1) ?? null;
        if (
          preDepth > 0 &&
          ev.activatedBy &&
          ev.sourcePermanentId &&
          ev.sourceCardId &&
          ev.sourcePermanentId !== parentSourcePerm &&
          (!parentTargetPerms || !parentTargetPerms.has(ev.sourcePermanentId))
        ) {
          // Effect-initiated refire/borrow targeting another permanent (e.g. BT24-102
          // activating an [Olympos XII] Digimon's [On Play]/[When Digivolving] effect):
          // Aegis emits no effectTargetsSelected, only activatedBy + sourcePermanentId.
          if (parentTargetPerms) parentTargetPerms.add(ev.sourcePermanentId);
          pushIntent(
            effectSeatStack.at(-1) ?? ev.seat ?? activeTurnSeat,
            {
              type: "respondDecision",
              decisionId: `borrow-tgt-${seq}`,
              response: { kind: "chooseTargets", instanceIds: [ev.sourcePermanentId] },
            },
            {
              resolved_ids: { [ev.sourcePermanentId]: ev.sourceCardId },
              resolved_card_id: ev.sourceCardId,
            },
          );
        }
        effectDepth += 1;
        effectSeatStack.push(ev.seat ?? activeTurnSeat);
        effectKeyStack.push(ev.effectKey ?? "");
        effectTimingStack.push(ev.timing ?? "");
        effectSourcePermStack.push(ev.sourcePermanentId ?? null);
        effectSourceInstStack.push(ev.sourceInstanceId ?? null);
        effectTargetPermsStack.push(new Set());
        effectPlayedPermsStack.push(new Set());
        effectDescStack.push(ev.description ?? "");
        effectRevealedCardsStack.push([]);
        effectRevealedAccountedStack.push([]);
        effectPendingSecDeclineStack.push(null);
        const matchedModalChoice =
          pendingEffectOptionChoice && pendingEffectOptionChoice.sourceCardId === ev.sourceCardId
            ? pendingEffectOptionChoice
            : null;
        if (matchedModalChoice) pendingEffectOptionChoice = null;
        if (preDepth === 0 && ev.timing === "Main" && ev.sourceCardId) {
          // Player-initiated [Main] / <Delay> activation (receiptOnly effectActivated
          // arrives only after resolution). Emit activateEffect directly instead of Optional.
          pushIntent(
            ev.seat ?? activeTurnSeat,
            {
              type: "activateEffect",
              sourceInstanceId: ev.sourceCardId,
              effectKey: ev.effectKey ?? "",
            },
            { memory_before: memBefore, resolved_card_id: ev.sourceCardId },
          );
          if (matchedModalChoice) {
            pushIntent(
              matchedModalChoice.seat,
              {
                type: "respondDecision",
                decisionId: `opt-${seq}`,
                response: { kind: "chooseOption", optionIndex: matchedModalChoice.optionIndex },
              },
              { resolved_card_id: ev.sourceCardId },
            );
          }
        } else if (matchedModalChoice) {
          // Modal "Activate 1 of the effects below:" trigger: emit ChooseOption directly
          // instead of Optional{accept:true} (which would blindly pick choice 0).
          pushIntent(
            matchedModalChoice.seat,
            {
              type: "respondDecision",
              decisionId: `opt-${seq}`,
              response: { kind: "chooseOption", optionIndex: matchedModalChoice.optionIndex },
            },
            { resolved_card_id: ev.sourceCardId },
          );
        } else if (
          ev.timing === "Security" &&
          ev.description &&
          !/you may|\bby\b/i.test(ev.description)
        ) {
          // Mandatory [Security] triggers (e.g. "[Security] Play this card without paying the cost.")
          // resolve automatically in digimon-engine without an optional prompt.
        } else if (/\/keyword\/Raid$/i.test(ev.effectKey ?? "")) {
          // Aegis fires effectTriggered(keyword/Raid) even when the player declines <Raid>.
          // Accept only if a redirected attackDeclared occurs before effectResolved.
          let raidRedirected = false;
          for (let k = fIdx; k < Math.min(frames.length, fIdx + 5); k++) {
            const fevs = frames[k].events ?? [];
            const startE = k === fIdx ? eIdx + 1 : 0;
            let ended = false;
            for (let j = startE; j < fevs.length; j++) {
              const nev = fevs[j];
              if (nev.kind === "attackDeclared" && nev.redirected) {
                raidRedirected = true;
                ended = true;
                break;
              }
              if (nev.kind === "effectResolved" && nev.effectKey === ev.effectKey) {
                ended = true;
                break;
              }
            }
            if (ended) break;
          }
          pushIntent(
            ev.seat,
            {
              type: "respondDecision",
              decisionId: ev.effectKey ?? `eff-${seq}`,
              response: { kind: "optional", accept: raidRedirected },
            },
            { resolved_card_id: ev.sourceCardId },
          );
        } else {
          // Look ahead within this effect (depth 0) for non-check security trash so
          // Stage 2 can disambiguate own-vs-opponent security EffectChoices (e.g. BT26-031).
          let trashedSecSeat;
          let secLookDepth = 0;
          for (let k = fIdx; k < Math.min(frames.length, fIdx + 6); k++) {
            const fevs = frames[k].events ?? [];
            const startE = k === fIdx ? eIdx + 1 : 0;
            let ended = false;
            for (let j = startE; j < fevs.length; j++) {
              const nev = fevs[j];
              if (nev.kind === "effectTriggered") {
                secLookDepth++;
              } else if (nev.kind === "effectResolved") {
                if (secLookDepth === 0) {
                  ended = true;
                  break;
                }
                secLookDepth--;
              } else if (
                secLookDepth === 0 &&
                nev.kind === "cardsMoved" &&
                nev.from === "security" &&
                nev.to === "trash" &&
                !nev.fromSecurityCheck
              ) {
                const s = nev.fromSeat ?? nev.seat;
                if (typeof s === "number") {
                  trashedSecSeat = s;
                  ended = true;
                  break;
                }
              }
            }
            if (ended) break;
          }
          // Detect declined secondary-sentence "By trashing your top/bottom security card"
          // cost clauses (e.g. BT26-031 / BT25-043 [Main]) where the mandatory first sentence
          // resolves but the player declined the follow-up security-trash EffectChoice.
          // Defer emitting Optional{accept:false} until effectResolved so it lands AFTER any
          // mandatory target selection for the first sentence.
          if (
            trashedSecSeat === undefined &&
            /\.\s*(?:Then,\s*)?by\s+trashing\s+your\s+(?:top|bottom|top\s+or\s+bottom)\s+security\s+card\b/i.test(
              ev.description ?? "",
            )
          ) {
            const secOwner = ev.seat ?? activeTurnSeat;
            if ((prevState?.players?.[secOwner]?.securityCount ?? 0) > 0) {
              effectPendingSecDeclineStack[effectPendingSecDeclineStack.length - 1] = {
                seat: secOwner,
                sourceCardId: ev.sourceCardId ?? null,
              };
            }
          }
          // Detect declined optional "place the top card of your deck face down under this Tamer"
          // effects (e.g. ST23-13/ST24-13/ST24-14) where Aegis still fires effectTriggered for a
          // mandatory "Then..." clause (e.g. +1 memory) without moving any card from deck under it.
          let optionalAccept = true;
          if (/you may place the top card of your deck face down under/i.test(ev.description ?? "")) {
            let movedDeckUnder = false;
            let duDepth = 0;
            for (let k = fIdx; k < Math.min(frames.length, fIdx + 6); k++) {
              const fevs = frames[k].events ?? [];
              const startE = k === fIdx ? eIdx + 1 : 0;
              let ended = false;
              for (let j = startE; j < fevs.length; j++) {
                const nev = fevs[j];
                if (nev.kind === "effectTriggered") {
                  duDepth++;
                } else if (nev.kind === "effectResolved") {
                  if (duDepth === 0) {
                    ended = true;
                    break;
                  }
                  duDepth--;
                } else if (
                  duDepth === 0 &&
                  nev.kind === "cardsMoved" &&
                  nev.from === "deck" &&
                  (nev.to === "battleArea" || nev.to === "digivolutionCards") &&
                  nev.placedUnder
                ) {
                  movedDeckUnder = true;
                  ended = true;
                  break;
                }
              }
              if (ended) break;
            }
            optionalAccept = movedDeckUnder;
          }
          // Signal optional accept/decline hint if engine prompts for this effect
          pushIntent(
            ev.seat,
            {
              type: "respondDecision",
              decisionId: ev.effectKey ?? `eff-${seq}`,
              response: { kind: "optional", accept: optionalAccept },
            },
            {
              resolved_card_id: ev.sourceCardId,
              ...(typeof trashedSecSeat === "number" ? { trashed_security_seat: trashedSecSeat } : {}),
            },
          );
          // Tamer-becomes-Digimon target inference (e.g. AD1-021 "1 of your [Marcus Damon]s
          // is also treated as a 6000 DP Digimon and can't digivolve"): Aegis emits no
          // effectTargetsSelected, only flipping currentDP 0->positive & cannotDigivolve false->true.
          const effSeat = ev.seat ?? activeTurnSeat;
          let hasExplicitTargets = false;
          let resolvedFrameIdx = -1;
          for (let k = fIdx; k < Math.min(frames.length, fIdx + 8); k++) {
            const fevs = frames[k].events ?? [];
            const startE = k === fIdx ? eIdx + 1 : 0;
            let ended = false;
            for (let j = startE; j < fevs.length; j++) {
              const nev = fevs[j];
              if (nev.kind === "effectTargetsSelected") {
                hasExplicitTargets = true;
                ended = true;
                break;
              }
              if (nev.kind === "effectResolved" && nev.effectKey === ev.effectKey) {
                resolvedFrameIdx = k;
                ended = true;
                break;
              }
            }
            if (ended) break;
          }
          if (!hasExplicitTargets && typeof effSeat === "number") {
            const prevOwnBA = prevState?.players?.[effSeat]?.battleArea ?? [];
            const findTamerDigimonTarget = (st) =>
              (st?.players?.[effSeat]?.battleArea ?? []).find((p) => {
                if (!p?.permanentId) return false;
                const prevP = prevOwnBA.find((q) => q?.permanentId === p.permanentId);
                if (!prevP) return false;
                const gainedDp = (prevP.currentDP ?? 0) === 0 && (p.currentDP ?? 0) > 0;
                const gainedCannotDigi = !prevP.cannotDigivolve && Boolean(p.cannotDigivolve);
                const gainedOdp =
                  (prevP.currentDP ?? 0) === 0 &&
                  (prevP.originalDPOverride ?? 0) === 0 &&
                  (p.originalDPOverride ?? 0) > 0;
                return (gainedDp && gainedCannotDigi) || gainedOdp;
              });
            const tamerTarget =
              findTamerDigimonTarget(curState) ??
              (fIdx + 1 < frames.length ? findTamerDigimonTarget(frames[fIdx + 1].state) : null);
            if (tamerTarget?.permanentId) {
              const tPid = tamerTarget.permanentId;
              const tCid = tamerTarget.topCard?.cardId ?? findCardId(entityMap, prevState, tPid);
              if (tCid) {
                const trackedSet = effectTargetPermsStack.at(-1);
                if (trackedSet) trackedSet.add(tPid);
                pushIntent(
                  effSeat,
                  {
                    type: "respondDecision",
                    decisionId: `tamer-tgt-${seq}`,
                    response: { kind: "chooseTargets", instanceIds: [tPid] },
                  },
                  { resolved_ids: { [tPid]: tCid }, resolved_card_id: tCid },
                );
              }
            } else if (
              resolvedFrameIdx >= 0 &&
              /(?:\b1\s+of\s+your\b[^.]*(?:can't|cannot|isn't affected|aren't affected|don't affect|doesn't affect|immune)|(?:can't|cannot|isn't affected|aren't affected|don't affect|doesn't affect|immune)[^.]*\b1\s+of\s+your\b)/i.test(
                ev.description ?? "",
              )
            ) {
              // Single-target protection/immunity grant (e.g. BT26-029 "1 of your [TS] trait
              // Digimon can't have its DP reduced...", EX13-061 "their Digimon effects don't
              // affect 1 of your white Digimon"): Aegis emits no effectTargetsSelected,
              // flipping protectedFrom*/immuneToOpponent* on effectResolved or frame +1.
              const PROT_KEYS = [
                "protectedFromDpReduction",
                "protectedFromStackTrash",
                "protectedFromStackReturn",
                "protectedFromEffectDeletion",
                "protectedFromBattleDeletion",
                "protectedFromEffectReturn",
                "immuneToOpponentDigimonEffects",
                "immuneToOpponentOptionEffects",
                "immuneToOpponentTamerEffects",
              ];
              const findProtFlipped = (st) =>
                (st?.players?.[effSeat]?.battleArea ?? []).filter((p) => {
                  if (!p?.permanentId) return false;
                  const prevP = prevOwnBA.find((q) => q?.permanentId === p.permanentId);
                  if (!prevP && !(p.isToken || /^TOKEN[-_]/i.test(p.topCard?.cardId ?? ""))) return false;
                  return PROT_KEYS.some((key) => !prevP?.[key] && Boolean(p[key]));
                });
              const flipped =
                findProtFlipped(frames[resolvedFrameIdx]?.state).length > 0
                  ? findProtFlipped(frames[resolvedFrameIdx]?.state)
                  : resolvedFrameIdx + 1 < frames.length
                    ? findProtFlipped(frames[resolvedFrameIdx + 1]?.state)
                    : [];
              if (flipped.length === 1 && flipped[0]?.permanentId) {
                const pPid = flipped[0].permanentId;
                const pCid = flipped[0].topCard?.cardId ?? findCardId(entityMap, prevState, pPid);
                if (pCid) {
                  const trackedSet = effectTargetPermsStack.at(-1);
                  if (trackedSet) trackedSet.add(pPid);
                  pushIntent(
                    effSeat,
                    {
                      type: "respondDecision",
                      decisionId: `prot-tgt-${seq}`,
                      response: { kind: "chooseTargets", instanceIds: [pPid] },
                    },
                    { resolved_ids: { [pPid]: pCid }, resolved_card_id: pCid },
                  );
                }
              }
            }
          }
        }
        continue;
      }

      if (kind === "effectResolved") {
        const pendingSecDecline =
          effectPendingSecDeclineStack.length > 0 ? effectPendingSecDeclineStack.pop() : null;
        if (pendingSecDecline) {
          pushIntent(
            pendingSecDecline.seat,
            {
              type: "respondDecision",
              decisionId: `decline-sec-trash-${seq}`,
              response: { kind: "optional", accept: false },
            },
            pendingSecDecline.sourceCardId ? { resolved_card_id: pendingSecDecline.sourceCardId } : {},
          );
        }
        lastBattleWasEffectBattle = false;
        effectDepth = Math.max(0, effectDepth - 1);
        if (effectSeatStack.length > 0) effectSeatStack.pop();
        if (effectKeyStack.length > 0) effectKeyStack.pop();
        if (effectTimingStack.length > 0) effectTimingStack.pop();
        if (effectSourcePermStack.length > 0) effectSourcePermStack.pop();
        if (effectSourceInstStack.length > 0) effectSourceInstStack.pop();
        if (effectTargetPermsStack.length > 0) effectTargetPermsStack.pop();
        if (effectPlayedPermsStack.length > 0) effectPlayedPermsStack.pop();
        if (effectDescStack.length > 0) effectDescStack.pop();
        if (effectRevealedCardsStack.length > 0) effectRevealedCardsStack.pop();
        if (effectRevealedAccountedStack.length > 0) effectRevealedAccountedStack.pop();
        continue;
      }

      if (kind === "cardRevealed") {
        revealedThisFrame.push(ev);
        if (effectDepth > 0 && ev.cardId && (!ev.from || ev.from === "deck") && (!ev.zone || ev.zone === "deck")) {
          const revList = effectRevealedCardsStack.at(-1);
          if (revList) revList.push(ev.cardId);
        }
        continue;
      }

      if (kind === "resolutionOrderChosen") {
        const entries = ev.entries ?? [];
        const orderKeys = entries.map((en, idx) => en.sourceCardId ?? `slot-${idx}`);
        if (orderKeys.length > 0) {
          pushIntent(ev.seat, {
            type: "respondDecision",
            decisionId: `order-${seq}`,
            response: { kind: "orderTriggers", order: orderKeys, optionalAnswers: {} },
          });
        }
        continue;
      }

      if (kind === "cardPlayed") {
        if (ev.instanceId && ev.cardId) entityMap.set(ev.instanceId, ev.cardId);
        if (ev.permanentId && ev.cardId) entityMap.set(ev.permanentId, ev.cardId);
        if (ev.fromZone === "resolvingOption") continue;
        const activeEffKey = effectKeyStack.at(-1) ?? "";
        const activeEffTiming = effectTimingStack.at(-1) ?? "";
        // Self-playing triggers (`<Fortitude>`, `[Security] Play this card...`) and
        // Delay/Field Option self-placement (`cardPlayed` with no `fromZone` whose
        // `instanceId` equals the active effect's `sourceInstanceId`, e.g. ST23-15/P-204)
        // resolve automatically in digimon-engine without a card-selection prompt.
        if (
          effectDepth > 0 &&
          (activeEffKey.startsWith("keyword/") ||
            activeEffTiming === "Security" ||
            (!ev.fromZone && ev.instanceId && ev.instanceId === effectSourceInstStack.at(-1)))
        ) {
          continue;
        }

        if (effectDepth > 0) {
          if (ev.permanentId) {
            const playedSet = effectPlayedPermsStack.at(-1);
            if (playedSet) playedSet.add(ev.permanentId);
          }
          const instKey = ev.instanceId ?? ev.cardId;
          pushIntent(
            ev.seat,
            {
              type: "respondDecision",
              decisionId: `eff-play-${seq}`,
              response: { kind: "selectCards", instanceIds: [instKey] },
            },
            {
              resolved_card_id: ev.cardId,
              resolved_ids: { [instKey]: ev.cardId },
              ...(ev.fromZone ? { from_zone: ev.fromZone } : {}),
            },
          );
          if (ev.permanentId && pendingPreEffPlayMats.length > 0) {
            const matched = [];
            const remaining = [];
            for (const item of pendingPreEffPlayMats) {
              if (item.permanentId === ev.permanentId) matched.push(item);
              else remaining.push(item);
            }
            pendingPreEffPlayMats = remaining;
            for (const item of matched) {
              pushIntent(
                item.seat,
                {
                  type: "respondDecision",
                  decisionId: `xros-mat-${seq}`,
                  response: { kind: "selectCards", instanceIds: item.cids },
                },
                { resolved_card_id: item.cids[0], from_zone: item.from },
              );
            }
          }
        } else if (ev.mechanic === "dna") {
          pushIntent(
            ev.seat,
            {
              type: "dnaDigivolve",
              materialPermanentIds: ev.sourceCardIds ?? [],
              instanceId: ev.instanceId ?? ev.cardId,
            },
            { memory_before: memBefore, resolved_card_id: ev.cardId },
          );
          flushPreCostSourceTrashes(ev.seat);
        } else {
          // Extract [Assembly] materials placed under the played permanent from trash
          // on the same and immediately following frames (before any triggered effect).
          const assemblyMatIds = [];
          const assemblyResolved = {};
          if (ev.permanentId && ev.mechanic !== "digiXros") {
            for (let k = fIdx; k < Math.min(frames.length, fIdx + 10); k++) {
              const fevs = frames[k].events ?? [];
              const startE = k === fIdx ? eIdx + 1 : 0;
              let matchedInFrame = false;
              let stopScan = false;
              for (let j = startE; j < fevs.length; j++) {
                const nev = fevs[j];
                if (
                  nev.kind === "cardsMoved" &&
                  nev.from === "trash" &&
                  (nev.to === "battleArea" || nev.to === "digivolutionCards") &&
                  nev.placedUnder?.permanentId === ev.permanentId
                ) {
                  matchedInFrame = true;
                  const cids = nev.cardIds ?? [];
                  const iids = nev.instanceIds ?? [];
                  const count = Math.max(cids.length, iids.length);
                  for (let m = 0; m < count; m++) {
                    const instId = iids[m];
                    const cid =
                      cids[m] ??
                      (instId ? findCardId(entityMap, prevState, instId) ?? findCardId(entityMap, curState, instId) : null);
                    const key = instId ?? cid;
                    if (key) {
                      assemblyMatIds.push(key);
                      if (instId && cid) assemblyResolved[instId] = cid;
                    }
                  }
                } else if (
                  k > fIdx &&
                  ["effectTriggered", "cardPlayed", "digivolved", "attackDeclared", "turnEnded"].includes(nev.kind)
                ) {
                  stopScan = true;
                  break;
                }
              }
              if (stopScan || (k > fIdx && !matchedInFrame)) break;
            }
          }
          pushIntent(
            ev.seat,
            {
              type: "playCard",
              instanceId: ev.instanceId ?? ev.cardId,
              ...(ev.mechanic === "digiXros" && Array.isArray(ev.sourceCardIds)
                ? { digiXros: { materialInstanceIds: ev.sourceCardIds } }
                : {}),
              ...(assemblyMatIds.length > 0
                ? { assembly: { materialInstanceIds: assemblyMatIds } }
                : {}),
            },
            {
              memory_before: memBefore,
              resolved_card_id: ev.cardId,
              ...(Object.keys(assemblyResolved).length > 0 ? { resolved_ids: assemblyResolved } : {}),
            },
          );
          flushPreCostSourceTrashes(ev.seat);
        }
        continue;
      }

      if (kind === "digivolved") {
        // Resolve the host's PRIOR top card BEFORE updating entityMap to the new top card
        const targetHostCard = findCardId(entityMap, prevState, ev.permanentId);
        if (ev.permanentId && ev.cardId) entityMap.set(ev.permanentId, ev.cardId);

        const isArtsDigivolveFromOption = events.some(
          (other) => other.kind === "cardsMoved" && other.from === "resolvingOption" && other.optionUsed === true,
        );
        if (isArtsDigivolveFromOption) {
          pushIntent(
            ev.seat,
            {
              type: "respondDecision",
              decisionId: `arts-evo-${seq}`,
              response: { kind: "chooseTargets", instanceIds: [ev.permanentId] },
            },
            {
              resolved_card_id: targetHostCard,
              resolved_target_card_id: ev.cardId,
              resolved_ids: targetHostCard ? { [ev.permanentId]: targetHostCard } : {},
            },
          );
          continue;
        }

        const digivolveMc =
          events.find((other) => other.kind === "memoryChanged" && other.reason === "digivolve") ??
          events.find((other) => other.kind === "memoryChanged" && other.reason === "payCost");
        const paidCost =
          digivolveMc &&
          typeof digivolveMc.from === "number" &&
          typeof digivolveMc.to === "number" &&
          digivolveMc.from - digivolveMc.to >= 0
            ? digivolveMc.from - digivolveMc.to
            : 0;

        const evoFromMove = events.find(
          (other) =>
            other.kind === "cardsMoved" &&
            (other.to === "battleArea" || other.to === "breeding") &&
            (other.from === "hand" ||
              other.from === "trash" ||
              other.from === "digivolutionCards" ||
              other.from === "security") &&
            (other.fromSeat === undefined || other.fromSeat === ev.seat),
        );
        const evoFromZone = ev.fromZone ?? evoFromMove?.from;

        if (effectDepth > 0) {
          pushIntent(
            ev.seat,
            {
              type: "respondDecision",
              decisionId: `eff-evo-${seq}`,
              response: { kind: "selectCards", instanceIds: [ev.cardId] },
            },
            {
              resolved_card_id: ev.cardId,
              resolved_target_card_id: targetHostCard,
              paid_cost: paidCost,
              ...(evoFromZone ? { from_zone: evoFromZone } : {}),
            },
          );
        } else {
          pushIntent(
            ev.seat,
            {
              type: "digivolve",
              permanentId: ev.permanentId,
              instanceId: ev.cardId,
              useBlastDigivolve: ev.mechanic === "blast",
            },
            {
              memory_before: memBefore,
              resolved_card_id: ev.cardId,
              resolved_target_card_id: targetHostCard,
              paid_cost: paidCost,
              ...(evoFromZone ? { from_zone: evoFromZone } : {}),
            },
          );
          flushPreCostSourceTrashes(ev.seat);
        }
        continue;
      }

      if (kind === "attackDeclared" && ev.redirected) {
        const tgtPid = ev.target?.permanentId;
        if (tgtPid) {
          if (currentAttack) currentAttack.defenderPermanentId = tgtPid;
          const tgtCid = ev.targetCardId ?? findCardId(entityMap, prevState, tgtPid);
          const activeKey = effectKeyStack.at(-1) ?? "";
          const activeDesc = effectDescStack.at(-1) ?? "";
          if (tgtCid && /\/keyword\/Raid$/i.test(activeKey)) {
            pushIntent(
              effectSeatStack.at(-1) ?? ev.seat ?? activeTurnSeat,
              {
                type: "respondDecision",
                decisionId: `raid-tgt-${seq}`,
                response: { kind: "chooseTargets", instanceIds: [tgtPid] },
              },
              { resolved_ids: { [tgtPid]: tgtCid }, resolved_card_id: tgtCid },
            );
          } else if (
            tgtCid &&
            effectDepth > 0 &&
            !/to this digimon/i.test(activeDesc)
          ) {
            // Attack-redirect effect targeting a chosen permanent (e.g. BT18-073
            // "change the attack target to 1 of your [Composite]/[Wicked God] Digimon").
            pushIntent(
              effectSeatStack.at(-1) ?? activeTurnSeat,
              {
                type: "respondDecision",
                decisionId: `redir-tgt-${seq}`,
                response: { kind: "chooseTargets", instanceIds: [tgtPid] },
              },
              { resolved_ids: { [tgtPid]: tgtCid }, resolved_card_id: tgtCid },
            );
          }
        }
        continue;
      }

      if (kind === "attackDeclared" && !ev.redirected) {
        const tgt =
          ev.target?.kind === "permanent" || ev.target?.permanentId
            ? { kind: "permanent", permanentId: ev.target.permanentId }
            : { kind: "player" };
        currentAttack = {
          seat: ev.seat,
          permanentId: ev.attackerPermanentId,
          cardId: ev.attackerCardId,
          defenderPermanentId: tgt.kind === "permanent" ? tgt.permanentId : null,
        };
        pushIntent(
          ev.seat,
          { type: "attack", attackerPermanentId: ev.attackerPermanentId, target: tgt },
          {
            memory_before: memBefore,
            resolved_card_id: ev.attackerCardId,
            resolved_target_card_id: ev.targetCardId ?? findCardId(entityMap, prevState, tgt.permanentId),
          },
        );
        continue;
      }

      if (kind === "attackEnded") {
        currentAttack = null;
        lastBattleWasEffectBattle = false;
        continue;
      }

      if (kind === "battleCompared") {
        lastBattleWasEffectBattle = Boolean(ev.effectBattle);
        continue;
      }

      if (kind === "effectActivated" && !ev.receiptOnly && effectDepth === 0) {
        // Aegis emits trailing non-receiptOnly effectActivated after counterResolved
        // during attacks (e.g. BT26-103 Counter, Blast Digivolve) whose effect already
        // resolved via effectTriggered/digivolved; never emit a Main activateEffect for them.
        const isPostCounterReceipt =
          currentAttack !== null ||
          events.some((other) => other.kind === "counterResolved") ||
          (fIdx > 0 && (frames[fIdx - 1].events ?? []).some((other) => other.kind === "counterResolved"));
        if (isPostCounterReceipt) continue;
        pushIntent(
          ev.seat,
          {
            type: "activateEffect",
            sourceInstanceId: ev.sourceCardId,
            effectKey: ev.effectKey ?? "",
          },
          { memory_before: memBefore, resolved_card_id: ev.sourceCardId },
        );
        continue;
      }

      if (kind === "blocked") {
        const blockerCid = findCardId(entityMap, prevState, ev.blockerPermanentId);
        if (currentAttack) currentAttack.defenderPermanentId = ev.blockerPermanentId;
        pushIntent(1 - activeTurnSeat, { type: "declareBlock", blockerPermanentId: ev.blockerPermanentId }, {
          resolved_card_id: blockerCid,
        });
        continue;
      }

      if (kind === "blockDeclined") {
        pushIntent(1 - activeTurnSeat, { type: "declineBlock" });
        continue;
      }

      if (kind === "counterWindowOpened") {
        // When a non-Blast field [Counter] effect activates (e.g. BT26-103 [Counter]),
        // Aegis executes its body inside the counter window without a leading
        // effectTriggered and emits counterResolved(activated:true) + effectActivated
        // at the end. Look ahead and emit respondCounter right when CounterTiming opens.
        let crIdx = -1;
        let crAct = false;
        let hasBlast = false;
        let counterEa = null;
        for (let k = fIdx; k < Math.min(frames.length, fIdx + 30); k++) {
          for (const nev of frames[k].events ?? []) {
            if (nev.kind === "digivolved" && nev.mechanic === "blast") hasBlast = true;
            if (nev.kind === "counterResolved") {
              crIdx = k;
              crAct = nev.activated === true;
            }
            if (crIdx >= 0 && k <= crIdx + 1 && nev.kind === "effectActivated" && !nev.receiptOnly) {
              counterEa = nev;
            }
          }
          if (crIdx >= 0 && k > crIdx) break;
        }
        if (
          crAct &&
          !hasBlast &&
          counterEa?.sourceCardId &&
          !/^blast-digivolve/i.test(counterEa.effectKey ?? "")
        ) {
          pushIntent(
            counterEa.seat ?? 1 - activeTurnSeat,
            {
              type: "respondCounter",
              sourceInstanceId: counterEa.sourceCardId,
              effectKey: counterEa.effectKey ?? "",
            },
            { resolved_card_id: counterEa.sourceCardId },
          );
        }
        continue;
      }

      if (kind === "counterResolved" && ev.activated === false) {
        pushIntent(1 - activeTurnSeat, { type: "respondCounter" });
        continue;
      }

      if (kind === "allianceResolved") {
        // Aegis omits allyPermanentId from allianceResolved; detect the chosen ally
        // by diffing battleArea isSuspended (false -> true) into curState / nextState.
        const promptEv =
          events.find((other) => other.kind === "alliancePrompt") ??
          (fIdx > 0 ? (frames[fIdx - 1].events ?? []).find((other) => other.kind === "alliancePrompt") : null);
        const elig = new Set(promptEv?.eligibleAllyIds ?? []);
        const prevBA = prevState?.players?.[activeTurnSeat]?.battleArea ?? [];
        const findSuspendedAlly = (st) => {
          const ba = st?.players?.[activeTurnSeat]?.battleArea ?? [];
          return ba.find((p) => {
            if (!p?.permanentId || p.permanentId === ev.permanentId) return false;
            if (elig.size > 0 && !elig.has(p.permanentId)) return false;
            if (!(p.isSuspended || p.suspended)) return false;
            const prevP = prevBA.find((q) => q?.permanentId === p.permanentId);
            return Boolean(prevP && !(prevP.isSuspended || prevP.suspended));
          });
        };
        const allyPerm =
          findSuspendedAlly(curState) ??
          (fIdx + 1 < frames.length ? findSuspendedAlly(frames[fIdx + 1].state) : null);
        if (allyPerm?.permanentId) {
          const allyPid = allyPerm.permanentId;
          const allyCid = allyPerm.topCard?.cardId ?? findCardId(entityMap, prevState, allyPid);
          pushIntent(
            activeTurnSeat,
            { type: "respondAlliance", allyPermanentId: allyPid },
            {
              resolved_ids: allyCid ? { [allyPid]: allyCid } : {},
              ...(allyCid ? { resolved_card_id: allyCid } : {}),
            },
          );
        } else {
          pushIntent(activeTurnSeat, { type: "respondAlliance" });
        }
        continue;
      }

      if (kind === "evadeResolved") {
        const cid = findCardId(entityMap, prevState, ev.permanentId);
        let ownerSeat = ev.seat;
        if (typeof ownerSeat !== "number" && ev.permanentId) {
          for (let s = 0; s < 2; s++) {
            if ((prevState?.players?.[s]?.battleArea ?? []).some((p) => p?.permanentId === ev.permanentId)) {
              ownerSeat = s;
              break;
            }
          }
        }
        pushIntent(
          typeof ownerSeat === "number" ? ownerSeat : activeTurnSeat,
          { type: "respondEvade", permanentId: ev.permanentId, accept: Boolean(ev.accepted) },
          { resolved_card_id: cid },
        );
        continue;
      }

      if (kind === "barrierResolved") {
        const cid = findCardId(entityMap, prevState, ev.permanentId);
        if (currentAttack) currentAttack.barrierEmitted = true;
        let ownerSeat = ev.seat;
        if (typeof ownerSeat !== "number" && ev.permanentId) {
          for (let s = 0; s < 2; s++) {
            if ((prevState?.players?.[s]?.battleArea ?? []).some((p) => p?.permanentId === ev.permanentId)) {
              ownerSeat = s;
              break;
            }
          }
        }
        pushIntent(
          typeof ownerSeat === "number" ? ownerSeat : activeTurnSeat,
          { type: "respondBarrier", permanentId: ev.permanentId, accept: Boolean(ev.accepted) },
          { resolved_card_id: cid },
        );
        continue;
      }

      if (kind === "effectTargetsSelected") {
        const targetPids = ev.targetPermanentIds ?? [];
        const playedInEff = effectPlayedPermsStack.at(-1);
        // Aegis emits redundant effectTargetsSelected pointing solely at the permanent
        // just played by the same effect (e.g. EX13-060 auto-granting <Rush>); skip it.
        if (
          effectDepth > 0 &&
          targetPids.length > 0 &&
          playedInEff &&
          targetPids.every((pid) => playedInEff.has(pid))
        ) {
          continue;
        }
        const resolved = {};
        const cids = [];
        const trackedSet = effectTargetPermsStack.at(-1);
        for (const pid of targetPids) {
          const cid = findCardId(entityMap, prevState, pid);
          if (cid) {
            resolved[pid] = cid;
            cids.push(pid);
            if (trackedSet) trackedSet.add(pid);
          }
        }
        if (cids.length > 0) {
          pushIntent(
            ev.seat ?? effectSeatStack.at(-1) ?? activeTurnSeat,
            {
              type: "respondDecision",
              decisionId: `tgt-${seq}`,
              response: { kind: "chooseTargets", instanceIds: cids },
            },
            { resolved_ids: resolved },
          );
        }
        continue;
      }

      if (kind === "gameOver") {
        const winSeat = ev.result?.winnerSeat ?? curState?.winnerSeat;
        if (
          typeof winSeat === "number" &&
          (winSeat === 0 || winSeat === 1) &&
          ["surrender", "forfeit", "disconnect", "timeout"].includes(ev.reason)
        ) {
          pushIntent(1 - winSeat, { type: "surrender" }, { memory_before: memBefore });
        }
        continue;
      }

      if (
        kind === "cardsMoved" &&
        effectDepth === 0 &&
        ev.from === "security" &&
        ev.to === "trash" &&
        !ev.fromSecurityCheck &&
        currentAttack &&
        !currentAttack.barrierEmitted &&
        !events.some((other) => other.kind === "barrierResolved")
      ) {
        const secSeat = ev.fromSeat ?? ev.seat;
        if (secSeat === currentAttack.seat && currentAttack.permanentId) {
          pushIntent(
            currentAttack.seat,
            { type: "respondBarrier", permanentId: currentAttack.permanentId, accept: true },
            { resolved_card_id: currentAttack.cardId },
          );
          continue;
        }
        if (secSeat === 1 - currentAttack.seat && currentAttack.defenderPermanentId) {
          const defCid = findCardId(entityMap, prevState, currentAttack.defenderPermanentId);
          pushIntent(
            secSeat,
            { type: "respondBarrier", permanentId: currentAttack.defenderPermanentId, accept: true },
            { resolved_card_id: defCid },
          );
          continue;
        }
      }

      if (
        kind === "cardsMoved" &&
        effectDepth === 0 &&
        ev.from === "digivolutionCards" &&
        ev.to === "trash" &&
        ev.fromHost?.permanentId &&
        ev.trashedSources
      ) {
        const hostPid = ev.fromHost.permanentId;
        const hostCid = ev.fromHost.hostCardId ?? findCardId(entityMap, prevState, hostPid);
        const srcSeat = ev.fromSeat ?? ev.seat ?? activeTurnSeat;
        pendingPreCostSourceTrashes.push({
          seat: srcSeat,
          hostPid,
          hostCid,
          sourceCardId: ev.trashedSources.sourceCardId ?? hostCid,
        });
        continue;
      }

      if (kind === "cardsMoved" && effectDepth > 0) {
        const deciderSeat = effectSeatStack.at(-1) ?? activeTurnSeat;
        const revAccounted = effectRevealedAccountedStack.at(-1);
        if (ev.from === "deck" && ev.to === "hand" && Array.isArray(ev.cardIds) && ev.cardIds.length > 0) {
          if (revAccounted) revAccounted.push(...ev.cardIds.filter(Boolean));
          pushIntent(
            ev.seat ?? deciderSeat,
            {
              type: "respondDecision",
              decisionId: `rev-pick-${seq}`,
              response: { kind: "selectCards", instanceIds: ev.cardIds },
            },
            { resolved_card_id: ev.cardIds[0] },
          );
        } else if (
          (ev.to === "deckBottom" || ev.to === "deckTop" || ev.to === "deck") &&
          ev.deckReturnOrder &&
          (ev.from === "deck" || ev.from === "reveal" || !ev.from) &&
          Array.isArray(ev.cardIds) &&
          ev.cardIds.length > 0
        ) {
          if (revAccounted) revAccounted.push(...ev.cardIds.filter(Boolean));
          // Single-card deckBottom returns have no ordering choice in digimon-engine
          // (auto-resolved), unless the effect asks for top-vs-bottom placement.
          const needsOrderRow =
            ev.cardIds.length >= 2 ||
            ev.to === "deck" ||
            ev.to === "deckTop" ||
            /top or bottom/i.test(effectDescStack.at(-1) ?? "");
          if (needsOrderRow) {
            pushIntent(ev.seat ?? deciderSeat, {
              type: "respondDecision",
              decisionId: `order-${seq}`,
              response: {
                kind: "orderCards",
                order: ev.cardIds,
                direction: ev.to === "deckBottom" ? "bottom" : "top",
              },
            });
          }
        } else if (
          ev.from === "deck" &&
          ev.to === "battleArea" &&
          ev.placedUnder?.permanentId &&
          (effectRevealedCardsStack.at(-1)?.length ?? 0) > 0
        ) {
          // Reveal-and-place-under-Tamer (e.g. ST24-04 / ST23-06 / EX13-026):
          // infer the exact revealed card placed face-down by subtracting all other
          // deck moves within this same effect from the revealed cards pool.
          const revPool = effectRevealedCardsStack.at(-1) ?? [];
          const accounted = [...(revAccounted ?? [])];
          let lookDepth = 0;
          for (let k = fIdx; k < Math.min(frames.length, fIdx + 8); k++) {
            const fevs = frames[k].events ?? [];
            const startE = k === fIdx ? eIdx + 1 : 0;
            let ended = false;
            for (let j = startE; j < fevs.length; j++) {
              const nev = fevs[j];
              if (nev.kind === "effectTriggered") {
                lookDepth++;
              } else if (nev.kind === "effectResolved") {
                if (lookDepth === 0) {
                  ended = true;
                  break;
                }
                lookDepth--;
              } else if (
                lookDepth === 0 &&
                nev.kind === "cardsMoved" &&
                nev.from === "deck" &&
                Array.isArray(nev.cardIds) &&
                nev.cardIds.length > 0
              ) {
                accounted.push(...nev.cardIds.filter(Boolean));
              }
            }
            if (ended) break;
          }
          const inferred = multisetSubtract(revPool, accounted);
          if (inferred.length > 0) {
            if (revAccounted) revAccounted.push(...inferred);
            pushIntent(
              ev.fromSeat ?? ev.seat ?? deciderSeat,
              {
                type: "respondDecision",
                decisionId: `rev-place-${seq}`,
                response: { kind: "selectCards", instanceIds: inferred },
              },
              { resolved_card_id: inferred[0] },
            );
          }
          const hostPid = ev.placedUnder.permanentId;
          if (hostPid && hostPid !== effectSourcePermStack.at(-1)) {
            const hostCid = findCardId(entityMap, prevState, hostPid);
            if (hostCid) {
              pushIntent(
                ev.fromSeat ?? ev.seat ?? deciderSeat,
                {
                  type: "respondDecision",
                  decisionId: `rev-place-tgt-${seq}`,
                  response: { kind: "chooseTargets", instanceIds: [hostPid] },
                },
                { resolved_ids: { [hostPid]: hostCid }, resolved_card_id: hostCid },
              );
            }
          }
        } else if (
          ev.from === "deck" &&
          ev.to === "battleArea" &&
          ev.placedUnder?.permanentId &&
          ev.placedUnder.permanentId !== effectSourcePermStack.at(-1)
        ) {
          // Non-reveal top-of-deck placement under another permanent (e.g. ST24-09 / ST24-04
          // placing top of deck face down under 1 of your [DATA SQUAD] Tamers): Aegis emits
          // deckToUnder + placedUnder without effectTargetsSelected.
          const hostPid = ev.placedUnder.permanentId;
          const alreadySelected = effectTargetPermsStack.at(-1);
          if (!alreadySelected || !alreadySelected.has(hostPid)) {
            const hostCid = findCardId(entityMap, prevState, hostPid);
            if (hostCid) {
              if (alreadySelected) alreadySelected.add(hostPid);
              pushIntent(
                ev.fromSeat ?? ev.seat ?? deciderSeat,
                {
                  type: "respondDecision",
                  decisionId: `deck-under-tgt-${seq}`,
                  response: { kind: "chooseTargets", instanceIds: [hostPid] },
                },
                { resolved_ids: { [hostPid]: hostCid }, resolved_card_id: hostCid },
              );
            }
          }
        } else if (
          (ev.from === "hand" || ev.from === "trash") &&
          ev.to === "battleArea" &&
          ev.placedUnder?.permanentId &&
          !events.some((other) => other.kind === "cardPlayed" && other.permanentId === ev.placedUnder.permanentId)
        ) {
          const cids = [];
          if (Array.isArray(ev.cardIds) && ev.cardIds.length > 0) {
            cids.push(...ev.cardIds.filter(Boolean));
          } else {
            for (const instId of ev.instanceIds ?? []) {
              const cid = findCardId(entityMap, prevState, instId);
              if (cid) cids.push(cid);
            }
          }
          const hostPid = ev.placedUnder.permanentId;
          // If the host permanent is about to be created by a cardPlayed on the next 1-2
          // frames (e.g. DigiXros material placed under a not-yet-played permanent), defer
          // the material pick until right after `eff-play` so `eff-play`'s `from_zone` is
          // seen first by Stage 2 EffectChoice disambiguation.
          const isPrePlayMaterial =
            hostPid &&
            [fIdx + 1, fIdx + 2].some(
              (k) =>
                k < frames.length &&
                (frames[k].events ?? []).some(
                  (other) => other.kind === "cardPlayed" && other.permanentId === hostPid,
                ),
            );
          if (isPrePlayMaterial) {
            if (cids.length > 0) {
              pendingPreEffPlayMats.push({
                permanentId: hostPid,
                seat: ev.fromSeat ?? ev.seat ?? deciderSeat,
                cids,
                from: ev.from,
              });
            }
          } else {
            if (cids.length > 0) {
              pushIntent(
                ev.fromSeat ?? ev.seat ?? deciderSeat,
                {
                  type: "respondDecision",
                  decisionId: `${ev.from === "trash" ? "place-trash" : "place-hand"}-${seq}`,
                  response: { kind: "selectCards", instanceIds: cids },
                },
                { resolved_card_id: cids[0], from_zone: ev.from },
              );
            }
            if (hostPid) {
              const hostCid = findCardId(entityMap, prevState, hostPid);
              if (hostCid) {
                pushIntent(
                  ev.fromSeat ?? ev.seat ?? deciderSeat,
                  {
                    type: "respondDecision",
                    decisionId: `place-tgt-${seq}`,
                    response: { kind: "chooseTargets", instanceIds: [hostPid] },
                  },
                  { resolved_ids: { [hostPid]: hostCid }, resolved_card_id: hostCid },
                );
              }
            }
          }
        } else if (
          ev.from === "battleArea" &&
          ev.to === "security" &&
          Array.isArray(ev.instanceIds) &&
          ev.instanceIds.length > 0
        ) {
          // Permanent placed from battleArea into security during an active effect (e.g. BT25-044).
          const activeSourcePerm = effectSourcePermStack.at(-1);
          const alreadySelected = effectTargetPermsStack.at(-1);
          const ids = [];
          const resolved = {};
          const seatHints =
            typeof (ev.fromSeat ?? ev.seat) === "number" ? [ev.fromSeat ?? ev.seat] : [0, 1];
          for (const instId of ev.instanceIds) {
            let matchedPerm = null;
            for (const s of seatHints) {
              const ba = prevState?.players?.[s]?.battleArea ?? [];
              matchedPerm = ba.find(
                (p) =>
                  p?.permanentId &&
                  (p.topCard?.instanceId === instId ||
                    (p.stack ?? []).some((c) => c?.instanceId === instId)),
              );
              if (matchedPerm) break;
            }
            const pid = matchedPerm?.permanentId;
            const cid = matchedPerm?.topCard?.cardId ?? findCardId(entityMap, prevState, instId);
            if (!pid || !cid) continue;
            if (pid === activeSourcePerm) continue;
            if (alreadySelected && alreadySelected.has(pid)) continue;
            if (alreadySelected) alreadySelected.add(pid);
            ids.push(pid);
            resolved[pid] = cid;
          }
          if (ids.length > 0) {
            pushIntent(
              deciderSeat,
              {
                type: "respondDecision",
                decisionId: `sec-tgt-${seq}`,
                response: { kind: "chooseTargets", instanceIds: ids },
              },
              { resolved_ids: resolved, resolved_card_id: resolved[ids[0]] },
            );
          }
        } else if (
          (ev.from === "hand" || ev.from === "digivolutionCards") &&
          ev.to === "security"
        ) {
          // Card placed from hand or digivolution cards into security during an active
          // effect (e.g. BT25-038, BT22-041, BT27-043, EX5-070).
          const cids = [];
          if (Array.isArray(ev.cardIds) && ev.cardIds.length > 0) {
            cids.push(...ev.cardIds.filter(Boolean));
          } else {
            for (const instId of ev.instanceIds ?? []) {
              const cid = findCardId(entityMap, prevState, instId) ?? findCardId(entityMap, curState, instId);
              if (cid) cids.push(cid);
            }
          }
          if (cids.length > 0) {
            const hostPid = ev.fromHost?.permanentId;
            const hostCid = hostPid
              ? ev.fromHost.hostCardId ?? findCardId(entityMap, prevState, hostPid)
              : null;
            pushIntent(
              ev.fromSeat ?? ev.seat ?? deciderSeat,
              {
                type: "respondDecision",
                decisionId: `place-sec-${seq}`,
                response: { kind: "selectCards", instanceIds: cids },
              },
              {
                resolved_card_id: cids[0],
                from_zone: ev.from,
                ...(hostPid && hostCid ? { resolved_ids: { [hostPid]: hostCid } } : {}),
              },
            );
          }
        } else if (
          ev.from === "resolvingOption" &&
          ev.to === "battleArea" &&
          ev.placedUnder?.permanentId
        ) {
          const hostPid = ev.placedUnder.permanentId;
          const hostCid = findCardId(entityMap, prevState, hostPid);
          if (hostCid) {
            pushIntent(
              ev.fromSeat ?? ev.seat ?? deciderSeat,
              {
                type: "respondDecision",
                decisionId: `place-tgt-${seq}`,
                response: { kind: "chooseTargets", instanceIds: [hostPid] },
              },
              { resolved_ids: { [hostPid]: hostCid }, resolved_card_id: hostCid },
            );
          }
        } else if (ev.from === "trash" && ev.to === "hand") {
          const cids = [];
          if (Array.isArray(ev.cardIds) && ev.cardIds.length > 0) {
            cids.push(...ev.cardIds.filter(Boolean));
          } else {
            for (const instId of ev.instanceIds ?? []) {
              const cid = findCardId(entityMap, prevState, instId) ?? findCardId(entityMap, curState, instId);
              if (cid) cids.push(cid);
            }
          }
          if (cids.length > 0) {
            pushIntent(
              ev.fromSeat ?? ev.seat ?? deciderSeat,
              {
                type: "respondDecision",
                decisionId: `trash-hand-${seq}`,
                response: { kind: "selectCards", instanceIds: cids },
              },
              { resolved_card_id: cids[0] },
            );
          }
        } else if (ev.from === "battleArea" && ev.to === "battleArea" && Array.isArray(ev.instanceIds) && ev.instanceIds.length > 0) {
          // Relocating a battle-area card (e.g. Delay Option) face-down under a Tamer:
          // locate the destination permanent whose stack now contains the moved instanceId.
          const movedInst = ev.instanceIds[0];
          const prevOwnerArea = prevState?.players?.[deciderSeat]?.battleArea ?? [];
          const curOwnerArea = curState?.players?.[deciderSeat]?.battleArea ?? [];
          const hostPerm = curOwnerArea.find((perm) => {
            if (!perm?.permanentId || perm.permanentId === effectSourcePermStack.at(-1)) return false;
            const inCur = (perm.stack ?? []).some((s) => s?.instanceId === movedInst);
            if (!inCur) return false;
            const prevPerm = prevOwnerArea.find((p) => p?.permanentId === perm.permanentId);
            const inPrev = (prevPerm?.stack ?? []).some((s) => s?.instanceId === movedInst);
            return !inPrev;
          });
          if (hostPerm?.permanentId && hostPerm.topCard?.cardId) {
            const hostPid = hostPerm.permanentId;
            const hostCid = hostPerm.topCard.cardId;
            pushIntent(
              deciderSeat,
              {
                type: "respondDecision",
                decisionId: `relocate-${seq}`,
                response: { kind: "chooseTargets", instanceIds: [hostPid] },
              },
              { resolved_ids: { [hostPid]: hostCid }, resolved_card_id: hostCid },
            );
          }
        } else if (ev.from === "eggDeck" && ev.to === "breeding") {
          pushIntent(
            ev.seat ?? deciderSeat,
            {
              type: "respondDecision",
              decisionId: `eff-hatch-${seq}`,
              response: { kind: "optional", accept: true },
            },
            { resolved_card_id: ev.cardIds?.[0] },
          );
        } else if (
          ev.from === "unsuspended" &&
          ev.to === "suspended" &&
          Array.isArray(ev.instanceIds) &&
          ev.instanceIds.length > 0 &&
          !(effectKeyStack.at(-1) ?? "").includes("/alliance")
        ) {
          const activeSourcePerm = effectSourcePermStack.at(-1);
          const alreadySelected = effectTargetPermsStack.at(-1);
          const resolved = {};
          const ids = [];
          for (const pid of ev.instanceIds) {
            if (!pid || pid === activeSourcePerm) continue;
            if (alreadySelected && alreadySelected.has(pid)) continue;
            const cid = findCardId(entityMap, prevState, pid);
            if (cid) {
              resolved[pid] = cid;
              ids.push(pid);
              if (alreadySelected) alreadySelected.add(pid);
            }
          }
          if (ids.length > 0) {
            pushIntent(
              deciderSeat,
              {
                type: "respondDecision",
                decisionId: `tgt-${seq}`,
                response: { kind: "chooseTargets", instanceIds: ids },
              },
              { resolved_ids: resolved },
            );
          }
        } else if (
          ev.from === "battleArea" &&
          ev.to === "trash" &&
          ev.strippedStackTops?.reason === "deDigivolve" &&
          ev.strippedStackTops.permanentId
        ) {
          const targetPid = ev.strippedStackTops.permanentId;
          const alreadySelected = effectTargetPermsStack.at(-1);
          if (!alreadySelected || !alreadySelected.has(targetPid)) {
            const targetCid = ev.cardIds?.[0] ?? findCardId(entityMap, prevState, targetPid);
            if (targetCid) {
              if (alreadySelected) alreadySelected.add(targetPid);
              let deDigivolveCount = 1;
              let ddDepth = 0;
              for (let k = fIdx; k < Math.min(frames.length, fIdx + 12); k++) {
                const fevs = frames[k].events ?? [];
                const startE = k === fIdx ? eIdx + 1 : 0;
                let ended = false;
                for (let j = startE; j < fevs.length; j++) {
                  const nev = fevs[j];
                  if (nev.kind === "effectTriggered") {
                    ddDepth++;
                  } else if (nev.kind === "effectResolved") {
                    if (ddDepth === 0) {
                      ended = true;
                      break;
                    }
                    ddDepth--;
                  } else if (
                    ddDepth === 0 &&
                    nev.kind === "cardsMoved" &&
                    nev.from === "battleArea" &&
                    nev.to === "trash" &&
                    nev.strippedStackTops?.reason === "deDigivolve" &&
                    nev.strippedStackTops.permanentId === targetPid
                  ) {
                    deDigivolveCount++;
                  }
                }
                if (ended) break;
              }
              pushIntent(
                deciderSeat,
                {
                  type: "respondDecision",
                  decisionId: `dedigi-${seq}`,
                  response: { kind: "chooseTargets", instanceIds: [targetPid] },
                },
                {
                  resolved_ids: { [targetPid]: targetCid },
                  resolved_card_id: targetCid,
                  de_digivolve_count: deDigivolveCount,
                },
              );
            }
          }
        } else if (
          ev.from === "battleArea" &&
          Array.isArray(ev.deletedPermanents) &&
          ev.deletedPermanents.length > 0 &&
          !(ev.battleDeletion === true && !lastBattleWasEffectBattle)
        ) {
          const ids = [];
          const resolved = {};
          const activeSourcePerm = effectSourcePermStack.at(-1);
          const alreadySelected = effectTargetPermsStack.at(-1);
          for (const dp of ev.deletedPermanents) {
            if (dp.permanentId === activeSourcePerm) continue;
            if (alreadySelected && alreadySelected.has(dp.permanentId)) continue;
            if (dp.permanentId && dp.cardId) {
              resolved[dp.permanentId] = dp.cardId;
              ids.push(dp.permanentId);
            }
          }
          if (ids.length > 0) {
            pushIntent(
              deciderSeat,
              {
                type: "respondDecision",
                decisionId: `del-${seq}`,
                response: { kind: "chooseTargets", instanceIds: ids },
              },
              { resolved_ids: resolved },
            );
          }
        } else if (
          ev.from === "battleArea" &&
          ev.to === "trash" &&
          Array.isArray(ev.trashedPermanents) &&
          ev.trashedPermanents.length > 0
        ) {
          // Targeted trashing of another permanent in the battle area (e.g. BT23-047 / AD1-025
          // trashing an opponent's Option card in BA); exclude self-trashing Delay Options.
          const ids = [];
          const resolved = {};
          const activeSourcePerm = effectSourcePermStack.at(-1);
          const alreadySelected = effectTargetPermsStack.at(-1);
          for (const tp of ev.trashedPermanents) {
            if (!tp.permanentId || tp.permanentId === activeSourcePerm) continue;
            if (alreadySelected && alreadySelected.has(tp.permanentId)) continue;
            const cid = tp.cardId ?? findCardId(entityMap, prevState, tp.permanentId);
            if (cid) {
              if (alreadySelected) alreadySelected.add(tp.permanentId);
              resolved[tp.permanentId] = cid;
              ids.push(tp.permanentId);
            }
          }
          if (ids.length > 0) {
            pushIntent(
              deciderSeat,
              {
                type: "respondDecision",
                decisionId: `trash-perm-${seq}`,
                response: { kind: "chooseTargets", instanceIds: ids },
              },
              { resolved_ids: resolved, resolved_card_id: resolved[ids[0]] },
            );
          }
        } else if (
          ev.from === "digivolutionCards" &&
          (ev.to === "deckBottom" || ev.to === "deckTop" || ev.to === "deck")
        ) {
          // Digivolution card returned to deck during an active effect (e.g. BT27-068
          // replacement returning a digivolution card instead of another Digimon).
          const cids = [];
          if (Array.isArray(ev.cardIds) && ev.cardIds.length > 0) {
            cids.push(...ev.cardIds.filter(Boolean));
          } else {
            for (const instId of ev.instanceIds ?? []) {
              const cid = findCardId(entityMap, prevState, instId) ?? findCardId(entityMap, curState, instId);
              if (cid) cids.push(cid);
            }
          }
          if (cids.length > 0) {
            const hostPid = ev.fromHost?.permanentId;
            const hostCid = hostPid
              ? ev.fromHost.hostCardId ?? findCardId(entityMap, prevState, hostPid)
              : null;
            pushIntent(
              ev.fromSeat ?? ev.seat ?? deciderSeat,
              {
                type: "respondDecision",
                decisionId: `ret-src-${seq}`,
                response: { kind: "selectCards", instanceIds: cids },
              },
              {
                resolved_card_id: cids[0],
                from_zone: "digivolutionCards",
                ...(hostPid && hostCid ? { resolved_ids: { [hostPid]: hostCid } } : {}),
              },
            );
          }
        } else if (ev.from === "digivolutionCards" && ev.to === "trash" && ev.fromHost?.permanentId) {
          const hostPid = ev.fromHost.permanentId;
          const hostCid = ev.fromHost.hostCardId ?? findCardId(entityMap, prevState, hostPid);
          let trashedCids = Array.isArray(ev.cardIds) ? ev.cardIds.filter(Boolean) : [];
          if (trashedCids.length === 0 && Array.isArray(ev.instanceIds)) {
            for (const instId of ev.instanceIds) {
              const cid = findCardId(entityMap, prevState, instId) ?? findCardId(entityMap, curState, instId);
              if (cid) trashedCids.push(cid);
            }
          }
          if (hostCid) {
            pushIntent(
              deciderSeat,
              {
                type: "respondDecision",
                decisionId: `trash-src-${seq}`,
                response: { kind: "chooseTargets", instanceIds: [hostPid] },
              },
              {
                resolved_ids: { [hostPid]: hostCid },
                resolved_card_id: hostCid,
                ...(trashedCids.length > 0 ? { trashed_card_ids: trashedCids } : {}),
              },
            );
          }
        } else if (ev.from === "hand" && ev.to === "trash" && !ev.optionUsed) {
          const cids = [];
          if (Array.isArray(ev.cardIds) && ev.cardIds.length > 0) {
            cids.push(...ev.cardIds.filter(Boolean));
          } else {
            for (const instId of ev.instanceIds ?? []) {
              const cid = findCardId(entityMap, prevState, instId);
              if (cid) cids.push(cid);
            }
          }
          if (cids.length > 0) {
            pushIntent(
              ev.fromSeat ?? ev.seat ?? deciderSeat,
              {
                type: "respondDecision",
                decisionId: `discard-${seq}`,
                response: { kind: "selectCards", instanceIds: cids },
              },
              { resolved_card_id: cids[0] },
            );
          }
        }
      }
    }

    collectEntityMapFromState(curState, entityMap);
  }

  const finalState = frames[frames.length - 1]?.state;
  const winner = typeof record.winnerSeat === "number" ? record.winnerSeat : finalState?.winnerSeat ?? null;
  lines.push({
    type: "match_end",
    winner,
    total_turns: finalState?.turnCount ?? 0,
    reason: "extracted_from_aegis_replay",
  });

  return lines;
}

export function normalizeReplayRecord(record, deckOverrides = null) {
  if (record.format === "aegis-replay-inputs/1") {
    return normalizeInputRecord(record);
  }
  if (record.format === "aegis-replay") {
    return normalizeArchiveReplay(record, deckOverrides);
  }
  throw new Error(`Unsupported Aegis replay format: ${record.format ?? "unknown"}`);
}

// Run CLI when invoked directly
const isMain = process.argv[1] && import.meta.url.endsWith(process.argv[1].replace(/\\/g, "/").split("/").pop());
if (isMain) {
  const { input, out, deckOverride } = parseArgs(process.argv);
  const payload = readReplayJson(input);
  const overrides = deckOverride ? JSON.parse(fs.readFileSync(deckOverride, "utf8")) : null;
  const rows = normalizeReplayRecord(payload, overrides);
  const output = rows.map((r) => JSON.stringify(r)).join("\n") + "\n";

  if (out) {
    fs.writeFileSync(out, output, "utf8");
    console.error(`Wrote ${rows.length} trace rows to ${out}`);
  } else {
    process.stdout.write(output);
  }
}
