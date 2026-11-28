"""Aegis public replay fetcher, partial-deck classifier, admissibility gate, and batch converter.

Pulls public `.aegis-replay` archives from `https://aegis-digi.online/replays/public`,
classifies partial or full decks against `data/deck_library.json`, checks card
implementation & admissibility against `digimon_engine` + `data/card_admissibility.json`,
converts matching replays through `extract_aegis_trace.mjs` + `aegis-replay` into
`RecordingV1` JSONL, and verifies playback through `dcgo-replay`.
"""

from __future__ import annotations

import argparse
import gzip
import json
import math
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from collections import Counter, defaultdict
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Dict, Iterable, List, Optional, Sequence, Set, Tuple

DEFAULT_BASE_URL = "https://aegis-digi.online"
DEFAULT_RUN_DIR = Path("runs/aegis_replays")
DEFAULT_USER_AGENT = "DigimonTCG-AegisCorpus/1.0"

# ── Aegis State Patch Reconstruction ────────────────────────────────────────

def apply_replay_patch(previous: Any, patch: Any) -> Any:
    """Apply an Aegis delta patch (`r`, `o`, `a`/`n`, `d`) onto a prior state node."""
    if not isinstance(patch, dict):
        raise ValueError("Invalid replay patch")
    if "r" in patch:
        return patch["r"]
    if isinstance(patch.get("o"), dict):
        if not isinstance(previous, dict):
            raise ValueError("Replay object patch mismatch")
        nxt = dict(previous)
        for key, child in patch["o"].items():
            nxt[key] = apply_replay_patch(previous.get(key), child)
        for key in patch.get("d") or ():
            nxt.pop(key, None)
        return nxt
    if isinstance(patch.get("a"), dict):
        if not isinstance(previous, list):
            raise ValueError("Replay array patch mismatch")
        length = patch["n"]
        nxt = list(previous[:length]) + [None] * max(0, length - len(previous))
        for key, child in patch["a"].items():
            idx = int(key)
            nxt[idx] = apply_replay_patch(previous[idx] if idx < len(previous) else None, child)
        return nxt
    raise ValueError(f"Unsupported replay patch keys: {list(patch.keys())}")


def decode_aegis_replay_bytes(raw: bytes) -> Dict[str, Any]:
    """Decode plain or gzip-compressed `.aegis-replay` archive bytes into JSON."""
    payload = gzip.decompress(raw) if raw[:2] == b"\x1f\x8b" else raw
    return json.loads(payload.decode("utf-8"))


def materialize_frames(frames: Sequence[Dict[str, Any]]) -> List[Dict[str, Any]]:
    """Expand delta-patched `.aegis-replay` frames into full state snapshots."""
    state: Any = None
    out: List[Dict[str, Any]] = []
    for idx, frame in enumerate(frames):
        if "state" in frame:
            state = frame["state"]
        elif idx == 0:
            raise ValueError("Frame 0 missing initial full state")
        elif "patch" in frame:
            state = apply_replay_patch(state, frame["patch"])
        out.append({
            "atMs": frame.get("atMs", 0),
            "events": frame.get("events", []),
            "state": state,
        })
    return out


# ── Card Evidence Extraction ────────────────────────────────────────────────

@dataclass
class ReplayCardEvidence:
    replay_id: str
    format: str
    mode: str
    frame_count: int
    winner_seat: Optional[int]
    deck_icons: Tuple[Optional[str], Optional[str]]
    seat_full_decks: Tuple[Optional[List[str]], Optional[List[str]]]
    seat_full_eggs: Tuple[Optional[List[str]], Optional[List[str]]]
    seat_observed_cards: Tuple[Counter, Counter]
    seat_observed_eggs: Tuple[Counter, Counter]

    def set_prefixes(self, sets: Iterable[str]) -> Set[str]:
        prefixes = {s.upper().rstrip("-") + "-" for s in sets}
        found: Set[str] = set()
        for cid in self.all_known_cards():
            for pref in prefixes:
                if cid.startswith(pref):
                    found.add(pref.rstrip("-"))
        return found

    def all_observed_cards(self) -> Set[str]:
        out: Set[str] = set()
        for seat in (0, 1):
            out.update(self.seat_observed_cards[seat].keys())
            out.update(self.seat_observed_eggs[seat].keys())
        return out

    def all_known_cards(self) -> Set[str]:
        out = self.all_observed_cards()
        for icon in self.deck_icons:
            if icon:
                out.add(icon)
        for deck in self.seat_full_decks:
            if deck:
                out.update(deck)
        for eggs in self.seat_full_eggs:
            if eggs:
                out.update(eggs)
        return out


def _collect_zone_cards(player: Dict[str, Any], seen_insts: Dict[str, str], egg_insts: Dict[str, str]) -> None:
    for c in player.get("hand") or ():
        if isinstance(c, dict) and c.get("instanceId") and c.get("cardId"):
            seen_insts[c["instanceId"]] = c["cardId"]
    for zone in ("trash", "delayZone"):
        for c in player.get(zone) or ():
            if isinstance(c, dict) and c.get("instanceId") and c.get("cardId"):
                seen_insts[c["instanceId"]] = c["cardId"]
    for c in player.get("securityView") or ():
        if isinstance(c, dict) and c.get("faceUp") and c.get("cardId"):
            key = c.get("instanceId") or f"sec:{c['cardId']}:{len(seen_insts)}"
            seen_insts.setdefault(key, c["cardId"])
    res_opt = player.get("resolvingOption")
    if isinstance(res_opt, dict) and res_opt.get("instanceId") and res_opt.get("cardId"):
        seen_insts[res_opt["instanceId"]] = res_opt["cardId"]

    perms = list(player.get("battleArea") or ())
    if player.get("breeding"):
        perms.append(player["breeding"])
    for perm in perms:
        if not isinstance(perm, dict):
            continue
        top = perm.get("topCard")
        if isinstance(top, dict) and top.get("instanceId") and top.get("cardId"):
            seen_insts[top["instanceId"]] = top["cardId"]
        for src in perm.get("stack") or ():
            if isinstance(src, dict) and src.get("instanceId") and src.get("cardId"):
                cid = src["cardId"]
                # Digi-Eggs sit at the bottom of a stack; track separately too
                if src.get("cardKind") in ("DigiEgg", "Digitama", 3):
                    egg_insts[src["instanceId"]] = cid
                else:
                    seen_insts[src["instanceId"]] = cid
        for lnk in perm.get("linked") or ():
            if isinstance(lnk, dict) and lnk.get("instanceId") and lnk.get("cardId"):
                seen_insts[lnk["instanceId"]] = lnk["cardId"]


def extract_replay_card_evidence(replay_obj: Dict[str, Any], replay_id: str = "") -> ReplayCardEvidence:
    """Walk expanded frames + decks metadata to recover exact observed cards per seat."""
    frames = materialize_frames(replay_obj.get("frames") or ())
    inst_cards: List[Dict[str, str]] = [{}, {}]
    egg_insts: List[Dict[str, str]] = [{}, {}]

    for frame in frames:
        players = (frame.get("state") or {}).get("players") or ()
        for seat in (0, 1):
            if seat < len(players) and isinstance(players[seat], dict):
                _collect_zone_cards(players[seat], inst_cards[seat], egg_insts[seat])
        for ev in frame.get("events") or ():
            seat = ev.get("seat")
            if seat not in (0, 1):
                continue
            kind = ev.get("kind")
            if kind == "hatched" and ev.get("cardId"):
                egg_insts[seat][ev.get("permanentId") or f"hatch:{len(egg_insts[seat])}"] = ev["cardId"]
            elif kind in ("cardPlayed", "digivolved", "movedFromBreeding") and ev.get("cardId"):
                inst_cards[seat][ev.get("instanceId") or f"{kind}:{len(inst_cards[seat])}"] = ev["cardId"]
            elif kind == "cardRevealed" and ev.get("cardId"):
                inst_cards[seat][f"rev:{ev['cardId']}:{len(inst_cards[seat])}"] = ev["cardId"]
            elif kind == "securityRevealed" and ev.get("revealedCardId"):
                inst_cards[seat][f"secrev:{ev['revealedCardId']}:{len(inst_cards[seat])}"] = ev["revealedCardId"]
            elif kind == "cardsMoved":
                to_seat = ev.get("seat") if ev.get("seat") in (0, 1) else seat
                for idx, cid in enumerate(ev.get("cardIds") or ()):
                    if cid:
                        insts = ev.get("instanceIds") or ()
                        key = insts[idx] if idx < len(insts) else f"moved:{cid}:{len(inst_cards[to_seat])}"
                        inst_cards[to_seat][key] = cid

    decks = replay_obj.get("decks") or [None, None]
    full_main = tuple(
        list(d["mainDeck"]) if isinstance(d, dict) and isinstance(d.get("mainDeck"), list) else None
        for d in (decks[0] if len(decks) > 0 else None, decks[1] if len(decks) > 1 else None)
    )
    full_egg = tuple(
        list(d["eggDeck"]) if isinstance(d, dict) and isinstance(d.get("eggDeck"), list) else None
        for d in (decks[0] if len(decks) > 0 else None, decks[1] if len(decks) > 1 else None)
    )
    icons_raw = replay_obj.get("deckIcons") or [None, None]
    icons: Tuple[Optional[str], Optional[str]] = (
        icons_raw[0] if len(icons_raw) > 0 else None,
        icons_raw[1] if len(icons_raw) > 1 else None,
    )

    obs_main = (
        Counter(c for c in inst_cards[0].values() if isinstance(c, str) and not c.startswith("TOKEN-")),
        Counter(c for c in inst_cards[1].values() if isinstance(c, str) and not c.startswith("TOKEN-")),
    )
    obs_egg = (
        Counter(c for c in egg_insts[0].values() if isinstance(c, str) and not c.startswith("TOKEN-")),
        Counter(c for c in egg_insts[1].values() if isinstance(c, str) and not c.startswith("TOKEN-")),
    )
    return ReplayCardEvidence(
        replay_id=replay_id or str(replay_obj.get("id") or ""),
        format=str(replay_obj.get("format") or "unspecified"),
        mode=str(replay_obj.get("mode") or "unknown"),
        frame_count=int(replay_obj.get("frameCount") or len(frames)),
        winner_seat=replay_obj.get("winnerSeat"),
        deck_icons=icons,
        seat_full_decks=full_main,  # type: ignore[arg-type]
        seat_full_eggs=full_egg,    # type: ignore[arg-type]
        seat_observed_cards=obs_main,
        seat_observed_eggs=obs_egg,
    )


# ── Partial-List Archetype Classifier ───────────────────────────────────────

@dataclass
class ArchetypePrediction:
    archetype: Optional[str]
    confidence: float
    score: float
    runner_up: Optional[str] = None
    runner_up_score: float = 0.0
    matched_cards: int = 0
    observed_count: int = 0


def _try_canonicalize(name: str) -> str:
    try:
        from tools.meta_loader import canonicalize_archetype  # type: ignore
        return canonicalize_archetype(name)
    except Exception:
        return name


class PartialArchetypeClassifier:
    """IDF-weighted archetype classifier supporting partial observed card lists + deckIcons."""

    def __init__(self, deck_library: Dict[str, Any]):
        archetypes = deck_library.get("archetypes", {})
        merged: Dict[str, Counter] = defaultdict(Counter)
        merged_lists: Dict[str, int] = defaultdict(int)

        for raw_name, entry in archetypes.items():
            canon = _try_canonicalize(raw_name)
            for dl in entry.get("decklists") or ():
                counts: Counter = Counter()
                raw_payload = dl.get("decklist_json") if dl.get("decklist_json") is not None else dl.get("decklist")
                if isinstance(raw_payload, str):
                    try:
                        parsed = json.loads(raw_payload)
                    except json.JSONDecodeError:
                        parsed = None
                else:
                    parsed = raw_payload
                if isinstance(parsed, dict):
                    for cat in ("egg", "digimon", "tamer", "option"):
                        for item in parsed.get(cat) or ():
                            sc, num, cnt = item.get("set"), item.get("number"), item.get("count", 0)
                            if sc and num and cnt:
                                counts[f"{sc}-{num}"] += int(cnt)
                elif isinstance(parsed, list):
                    counts.update(c for c in parsed if isinstance(c, str))
                if counts:
                    merged_lists[canon] += 1
                    for cid in counts:
                        merged[canon][cid] += 1

        self.archetype_names = sorted(merged.keys())
        n_arch = max(len(self.archetype_names), 1)
        doc_freq: Counter = Counter()
        for cards in merged.values():
            doc_freq.update(cards.keys())

        self.idf: Dict[str, float] = {
            cid: math.log((n_arch + 1.0) / (df + 0.5)) + 0.5
            for cid, df in doc_freq.items()
        }
        # Normalize weights per archetype so sparse partial observations match cleanly
        self.arch_weights: Dict[str, Dict[str, float]] = {}
        self.arch_norms: Dict[str, float] = {}
        for name, card_freqs in merged.items():
            total_lists = max(merged_lists[name], 1)
            weights: Dict[str, float] = {}
            sq_sum = 0.0
            for cid, appear_cnt in card_freqs.items():
                freq = appear_cnt / total_lists
                w = (0.35 + 0.65 * freq) * self.idf.get(cid, 1.0)
                weights[cid] = w
                sq_sum += w * w
            self.arch_weights[name] = weights
            self.arch_norms[name] = math.sqrt(sq_sum) or 1.0

    @classmethod
    def from_file(cls, path: Path = Path("data/deck_library.json")) -> "PartialArchetypeClassifier":
        with open(path, encoding="utf-8") as f:
            return cls(json.load(f))

    def classify(
        self,
        observed_cards: Iterable[str],
        deck_icon: Optional[str] = None,
        full_deck: Optional[Iterable[str]] = None,
    ) -> ArchetypePrediction:
        query: Dict[str, float] = {}
        card_set = list(full_deck) if full_deck else list(observed_cards)
        obs_unique = set(card_set)
        if not obs_unique and not deck_icon:
            return ArchetypePrediction(None, 0.0, 0.0, observed_count=0)

        for cid in obs_unique:
            query[cid] = max(query.get(cid, 0.0), self.idf.get(cid, 1.0))
        if deck_icon:
            # deckIcons usually spotlight the deck's boss monster / key piece
            query[deck_icon] = query.get(deck_icon, 0.0) + self.idf.get(deck_icon, 1.5) * 1.5

        q_norm = math.sqrt(sum(v * v for v in query.values())) or 1.0
        scored: List[Tuple[float, str, int]] = []
        for name in self.archetype_names:
            aw = self.arch_weights[name]
            dot = 0.0
            hits = 0
            for cid, qw in query.items():
                w = aw.get(cid)
                if w:
                    dot += qw * w
                    hits += 1
            if hits == 0:
                continue
            sim = dot / (q_norm * self.arch_norms[name])
            scored.append((sim, name, hits))

        if not scored:
            return ArchetypePrediction(None, 0.0, 0.0, observed_count=len(obs_unique))
        scored.sort(reverse=True)
        top_score, top_name, top_hits = scored[0]
        ru_score, ru_name, _ = scored[1] if len(scored) > 1 else (0.0, None, 0)
        margin = (top_score - ru_score) / max(top_score, 1e-6)
        confidence = round(min(1.0, top_score * (0.65 + 0.35 * margin)), 4)
        return ArchetypePrediction(
            archetype=top_name,
            confidence=confidence,
            score=round(top_score, 4),
            runner_up=ru_name,
            runner_up_score=round(ru_score, 4),
            matched_cards=top_hits,
            observed_count=len(obs_unique),
        )


# ── Admissibility & Card Readiness Audit ────────────────────────────────────

@dataclass
class AdmissibilityAudit:
    observed_unimplemented: List[str] = field(default_factory=list)
    observed_blocked: List[str] = field(default_factory=list)
    full_unimplemented: List[str] = field(default_factory=list)
    full_blocked: List[str] = field(default_factory=list)

    @property
    def observed_playable(self) -> bool:
        return len(self.observed_unimplemented) == 0

    @property
    def observed_admissible(self) -> bool:
        return len(self.observed_unimplemented) == 0 and len(self.observed_blocked) == 0

    @property
    def full_playable(self) -> bool:
        return len(self.full_unimplemented) == 0

    @property
    def full_admissible(self) -> bool:
        return len(self.full_unimplemented) == 0 and len(self.full_blocked) == 0


def load_admissibility_cards(path: Path = Path("data/card_admissibility.json")) -> Dict[str, Any]:
    with open(path, encoding="utf-8") as f:
        data = json.load(f)
    return data.get("cards", data)


def load_engine_playable_ids() -> Set[str]:
    from digimon_gym.agents.gauntlet import load_playable_card_ids  # type: ignore
    return load_playable_card_ids()


def audit_replay_admissibility(
    evidence: ReplayCardEvidence,
    playable_ids: Set[str],
    admissibility_cards: Dict[str, Any],
) -> AdmissibilityAudit:
    observed = evidence.all_observed_cards()
    full_all = evidence.all_known_cards()

    obs_unimpl = sorted(c for c in observed if c not in playable_ids)
    obs_blocked = sorted(
        c for c in observed if not (admissibility_cards.get(c, {}) or {}).get("admissible", False)
    )
    full_unimpl = sorted(c for c in full_all if c not in playable_ids)
    full_blocked = sorted(
        c for c in full_all if not (admissibility_cards.get(c, {}) or {}).get("admissible", False)
    )
    return AdmissibilityAudit(
        observed_unimplemented=obs_unimpl,
        observed_blocked=obs_blocked,
        full_unimplemented=full_unimpl,
        full_blocked=full_blocked,
    )


# ── Rate-Limited Aegis Fetcher ──────────────────────────────────────────────

class TokenBucket:
    def __init__(self, capacity: int = 30, refill_sec: float = 2.0):
        self.capacity = float(capacity)
        self.tokens = float(capacity)
        self.refill_sec = refill_sec
        self.last = time.monotonic()

    def wait(self) -> None:
        now = time.monotonic()
        elapsed = now - self.last
        self.tokens = min(self.capacity, self.tokens + elapsed / self.refill_sec)
        self.last = now
        if self.tokens < 1.0:
            sleep_for = (1.0 - self.tokens) * self.refill_sec + 0.05
            time.sleep(sleep_for)
            self.tokens = 0.0
            self.last = time.monotonic()
        else:
            self.tokens -= 1.0


def _http_get(url: str, bucket: TokenBucket) -> bytes:
    for attempt in range(4):
        bucket.wait()
        req = urllib.request.Request(url, headers={"User-Agent": DEFAULT_USER_AGENT})
        try:
            with urllib.request.urlopen(req, timeout=25) as resp:
                return resp.read()
        except urllib.error.HTTPError as err:
            if err.code in (429, 502, 503) and attempt < 3:
                time.sleep(4.0 * (attempt + 1))
                continue
            raise
        except (urllib.error.URLError, TimeoutError):
            if attempt < 3:
                time.sleep(3.0 * (attempt + 1))
                continue
            raise
    raise RuntimeError(f"Failed GET {url}")


def fetch_public_replays(
    *,
    base_url: str = DEFAULT_BASE_URL,
    out_dir: Path = DEFAULT_RUN_DIR,
    format_filter: Optional[str] = "standard",
    sets_filter: Optional[Sequence[str]] = None,
    max_downloads: Optional[int] = None,
    only_icon_match: bool = False,
    max_consecutive_404: int = 15,
    retry_unavailable: bool = False,
) -> Dict[str, Any]:
    raw_dir = out_dir / "raw"
    raw_dir.mkdir(parents=True, exist_ok=True)
    bucket = TokenBucket(capacity=26, refill_sec=2.1)

    unavailable_path = out_dir / "unavailable_ids.json"
    unavailable_ids: Set[str] = set()
    if not retry_unavailable and unavailable_path.exists():
        try:
            loaded = json.loads(unavailable_path.read_text(encoding="utf-8"))
            if isinstance(loaded, list):
                unavailable_ids = {str(x) for x in loaded}
        except Exception:
            unavailable_ids = set()

    listings: List[Dict[str, Any]] = []
    cursor: Optional[str] = None
    while True:
        params: Dict[str, str] = {"limit": "50"}
        if format_filter and format_filter != "all":
            params["format"] = format_filter
        if cursor:
            params["cursor"] = cursor
        qs = urllib.parse.urlencode(params)
        page = json.loads(_http_get(f"{base_url}/replays/public?{qs}", bucket).decode("utf-8"))
        listings.extend(page.get("replays") or ())
        cursor = page.get("nextCursor")
        if not cursor:
            break

    index_path = out_dir / "public_index.json"
    index_path.write_text(json.dumps({"listings": listings}, indent=2), encoding="utf-8")

    prefixes = tuple(s.upper().rstrip("-") + "-" for s in (sets_filter or ()))
    candidates = listings
    if only_icon_match and prefixes:
        candidates = [
            r for r in listings
            if any(str(c).startswith(prefixes) for c in (r.get("summary", {}).get("deckIcons") or ()))
        ]
    if max_downloads is not None:
        candidates = candidates[:max_downloads]

    downloaded = 0
    cached = 0
    skipped_unavailable = 0
    errors: List[Dict[str, str]] = []
    consecutive_404 = 0
    upstream_file_unavailable = False
    unavailable_dirty = False
    total_candidates = len(candidates)

    def _flush_unavailable() -> None:
        nonlocal unavailable_dirty
        if unavailable_dirty:
            unavailable_path.write_text(
                json.dumps(sorted(unavailable_ids), indent=2),
                encoding="utf-8",
            )
            unavailable_dirty = False

    for idx, entry in enumerate(candidates, start=1):
        rid = entry["id"]
        dest = raw_dir / f"{rid}.aegis-replay"
        if dest.exists() and dest.stat().st_size > 0:
            cached += 1
            continue
        if rid in unavailable_ids:
            skipped_unavailable += 1
            continue
        try:
            blob = _http_get(f"{base_url}/replays/{rid}/file", bucket)
            consecutive_404 = 0
            # Store gzip-compressed on disk (~15x smaller); both Stage 1 (.mjs)
            # and Python decoders auto-detect 0x1f 0x8b magic bytes.
            if blob[:2] != b"\x1f\x8b":
                blob = gzip.compress(blob, compresslevel=6)
            dest.write_bytes(blob)
            downloaded += 1
            if (downloaded + len(errors)) % 25 == 0 or idx == total_candidates:
                _flush_unavailable()
                print(
                    f"[fetch] {idx}/{total_candidates} processed ({downloaded} new, {cached} cached, {skipped_unavailable} known-404, {len(errors)} err)",
                    file=sys.stderr,
                    flush=True,
                )
        except Exception as err:
            errors.append({"id": rid, "error": str(err)})
            if isinstance(err, urllib.error.HTTPError) and err.code == 404:
                consecutive_404 += 1
                unavailable_ids.add(rid)
                unavailable_dirty = True
            else:
                consecutive_404 = 0
            if (downloaded + len(errors)) % 25 == 0:
                _flush_unavailable()
                print(
                    f"[fetch] {idx}/{total_candidates} processed ({downloaded} new, {cached} cached, {skipped_unavailable} known-404, {len(errors)} err)",
                    file=sys.stderr,
                    flush=True,
                )
            if max_consecutive_404 > 0 and consecutive_404 >= max_consecutive_404:
                upstream_file_unavailable = True
                _flush_unavailable()
                print(
                    f"[fetch] stopping early after {consecutive_404} consecutive 404s on /replays/:id/file ({downloaded} new, {cached} cached)",
                    file=sys.stderr,
                    flush=True,
                )
                break

    _flush_unavailable()
    return {
        "total_listed": len(listings),
        "candidates": total_candidates,
        "downloaded": downloaded,
        "cached": cached,
        "skipped_unavailable": skipped_unavailable,
        "errors": errors,
        "upstream_file_unavailable": upstream_file_unavailable,
    }


def load_training_pool_decks(deck_pool_path: Path) -> Dict[str, List[Set[str]]]:
    """Load `decks.json` from a training pool grouped by normalized archetype name."""
    raw = json.loads(deck_pool_path.read_text(encoding="utf-8"))
    items = raw if isinstance(raw, list) else raw.get("decks", [])
    grouped: Dict[str, List[Set[str]]] = defaultdict(list)
    for item in items:
        if not isinstance(item, dict):
            continue
        raw_name = str(item.get("archetype") or item.get("name") or "").strip()
        if not raw_name:
            continue
        arch = raw_name.split(":sha256:")[0].strip()
        cards: Set[str] = set()
        for key in ("cards", "deck", "main_deck", "egg_deck"):
            val = item.get(key)
            if isinstance(val, list):
                cards.update(str(c).strip() for c in val if str(c).strip())
        if cards:
            grouped[arch].append(cards)
    return dict(grouped)


def match_training_pool_seat(
    seat_cards: Sequence[str],
    pool_decks: Dict[str, List[Set[str]]],
) -> Optional[Dict[str, Any]]:
    """Score one seat's observed/known cards against the training pool decklists."""
    obs = {c for c in seat_cards if c and not c.startswith("TOKEN-")}
    if not obs or not pool_decks:
        return None
    scored: List[Tuple[float, int, str]] = []
    for arch, lists in pool_decks.items():
        best_cnt = max(len(obs & dl) for dl in lists)
        scored.append((best_cnt / len(obs), best_cnt, arch))
    scored.sort(key=lambda item: (-item[0], -item[1], item[2]))
    top_frac, top_cnt, top_arch = scored[0]
    runner_arch = scored[1][2] if len(scored) > 1 else None
    runner_frac = scored[1][0] if len(scored) > 1 else 0.0
    return {
        "archetype": top_arch,
        "overlap_frac": round(top_frac, 4),
        "matched_cards": top_cnt,
        "observed_count": len(obs),
        "runner_up": runner_arch,
        "runner_up_overlap_frac": round(runner_frac, 4),
    }


def classify_corpus(
    *,
    out_dir: Path = DEFAULT_RUN_DIR,
    sets_filter: Sequence[str] = ("EX13", "BT27"),
    deck_library_path: Path = Path("data/deck_library.json"),
    admissibility_path: Path = Path("data/card_admissibility.json"),
    deck_pool_path: Optional[Path] = None,
    min_pool_overlap: float = 0.55,
) -> Dict[str, Any]:
    raw_dir = out_dir / "raw"
    classifier = PartialArchetypeClassifier.from_file(deck_library_path)
    adm_cards = load_admissibility_cards(admissibility_path)
    playable_ids = load_engine_playable_ids()
    pool_decks = load_training_pool_decks(deck_pool_path) if deck_pool_path else {}

    records: List[Dict[str, Any]] = []
    by_card: Dict[str, List[str]] = defaultdict(list)
    by_set: Dict[str, List[str]] = defaultdict(list)
    by_archetype: Dict[str, List[str]] = defaultdict(list)
    by_pool_archetype: Dict[str, List[str]] = defaultdict(list)

    for file_path in sorted(raw_dir.glob("*.aegis-replay")):
        try:
            obj = decode_aegis_replay_bytes(file_path.read_bytes())
            ev = extract_replay_card_evidence(obj, replay_id=file_path.stem)
        except Exception as err:
            records.append({"id": file_path.stem, "file": str(file_path), "decode_error": str(err)})
            continue

        matched_sets = sorted(ev.set_prefixes(sets_filter)) if sets_filter else []
        audit = audit_replay_admissibility(ev, playable_ids, adm_cards)
        p0_obs = list(ev.seat_observed_cards[0].keys()) + list(ev.seat_observed_eggs[0].keys())
        p1_obs = list(ev.seat_observed_cards[1].keys()) + list(ev.seat_observed_eggs[1].keys())
        p0_pred = classifier.classify(
            p0_obs,
            deck_icon=ev.deck_icons[0],
            full_deck=ev.seat_full_decks[0],
        )
        p1_pred = classifier.classify(
            p1_obs,
            deck_icon=ev.deck_icons[1],
            full_deck=ev.seat_full_decks[1],
        )

        seat0_all = sorted(set(p0_obs) | set(ev.seat_full_decks[0] or ()) | set(ev.seat_full_eggs[0] or ()))
        seat1_all = sorted(set(p1_obs) | set(ev.seat_full_decks[1] or ()) | set(ev.seat_full_eggs[1] or ()))
        all_observed = sorted(ev.all_observed_cards())
        all_known = sorted(ev.all_known_cards())
        all_sets = sorted({cid.split("-")[0] for cid in all_known if "-" in cid})

        pool_p0 = match_training_pool_seat(seat0_all, pool_decks) if pool_decks else None
        pool_p1 = match_training_pool_seat(seat1_all, pool_decks) if pool_decks else None
        pool_p0_ok = bool(pool_p0 and pool_p0["overlap_frac"] >= min_pool_overlap)
        pool_p1_ok = bool(pool_p1 and pool_p1["overlap_frac"] >= min_pool_overlap)

        for cid in all_known:
            by_card[cid].append(ev.replay_id)
        for sname in all_sets:
            by_set[sname].append(ev.replay_id)
        for pred in (p0_pred, p1_pred):
            if pred.archetype:
                if not by_archetype[pred.archetype] or by_archetype[pred.archetype][-1] != ev.replay_id:
                    by_archetype[pred.archetype].append(ev.replay_id)
        for p_ok, p_pred in ((pool_p0_ok, pool_p0), (pool_p1_ok, pool_p1)):
            if p_ok and p_pred:
                aname = p_pred["archetype"]
                if not by_pool_archetype[aname] or by_pool_archetype[aname][-1] != ev.replay_id:
                    by_pool_archetype[aname].append(ev.replay_id)

        records.append({
            "id": ev.replay_id,
            "file": str(file_path),
            "format": ev.format,
            "mode": ev.mode,
            "frame_count": ev.frame_count,
            "winner_seat": ev.winner_seat,
            "deck_icons": list(ev.deck_icons),
            "has_full_decks": [ev.seat_full_decks[0] is not None, ev.seat_full_decks[1] is not None],
            "seat0_cards": seat0_all,
            "seat1_cards": seat1_all,
            "all_observed_cards": all_observed,
            "all_known_cards": all_known,
            "all_sets": all_sets,
            "matched_sets": matched_sets,
            "seat0_archetype": p0_pred.__dict__,
            "seat1_archetype": p1_pred.__dict__,
            "pool_seat0_archetype": pool_p0,
            "pool_seat1_archetype": pool_p1,
            "pool_both_matched": pool_p0_ok and pool_p1_ok,
            "pool_either_matched": pool_p0_ok or pool_p1_ok,
            "observed_playable": audit.observed_playable,
            "observed_admissible": audit.observed_admissible,
            "observed_unimplemented": audit.observed_unimplemented,
            "observed_blocked": audit.observed_blocked,
            "full_playable": audit.full_playable,
            "full_admissible": audit.full_admissible,
            "full_unimplemented": audit.full_unimplemented,
            "full_blocked": audit.full_blocked,
        })

    set_counts = dict(sorted(((k, len(v)) for k, v in by_set.items()), key=lambda kv: (-kv[1], kv[0])))
    card_counts = dict(sorted(((k, len(v)) for k, v in by_card.items()), key=lambda kv: (-kv[1], kv[0])))
    archetype_counts = dict(sorted(((k, len(v)) for k, v in by_archetype.items()), key=lambda kv: (-kv[1], kv[0])))
    pool_archetype_counts = dict(
        sorted(((k, len(v)) for k, v in by_pool_archetype.items()), key=lambda kv: (-kv[1], kv[0]))
    )

    card_index = {
        "total_replays": len(records),
        "unique_cards": len(by_card),
        "set_counts": set_counts,
        "card_counts": card_counts,
        "archetype_counts": archetype_counts,
        "pool_archetype_counts": pool_archetype_counts,
        "by_set": {k: by_set[k] for k in sorted(by_set)},
        "by_archetype": {k: by_archetype[k] for k in sorted(by_archetype)},
        "by_pool_archetype": {k: by_pool_archetype[k] for k in sorted(by_pool_archetype)},
        "by_card": {k: by_card[k] for k in sorted(by_card)},
    }
    (out_dir / "card_index.json").write_text(json.dumps(card_index, indent=2), encoding="utf-8")

    manifest = {
        "total_files": len(records),
        "relevant_set_matches": sum(1 for r in records if r.get("matched_sets")),
        "pool_archetypes_total": len(pool_decks),
        "pool_both_matched": sum(1 for r in records if r.get("pool_both_matched")),
        "pool_either_matched": sum(1 for r in records if r.get("pool_either_matched")),
        "observed_playable": sum(1 for r in records if r.get("observed_playable")),
        "observed_admissible": sum(1 for r in records if r.get("observed_admissible")),
        "full_admissible": sum(1 for r in records if r.get("full_admissible")),
        "unique_cards_indexed": len(by_card),
        "set_counts": set_counts,
        "archetype_counts": archetype_counts,
        "pool_archetype_counts": pool_archetype_counts,
        "records": records,
    }
    manifest_path = out_dir / "manifest.json"
    manifest_path.write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    return manifest


def _find_rust_binary(name: str) -> List[str]:
    candidates = [
        Path(f"E:/cargo-target/reimagine_ui_hearthstone_style/debug/{name}.exe"),
        Path(f"target/debug/{name}.exe"),
        Path(f"target/release/{name}.exe"),
    ]
    for cand in candidates:
        if cand.exists():
            return [str(cand)]
    manifest = f"code/tools/{name}/Cargo.toml"
    return ["cargo", "run", "--manifest-path", manifest, "--"]


def _record_matches_archetypes(
    rec: Dict[str, Any],
    *,
    allowed_archetypes: Optional[Set[str]],
    match_mode: str,
    min_pool_overlap: float,
) -> bool:
    if not allowed_archetypes:
        return True
    norm_allowed = {a.lower() for a in allowed_archetypes}

    def _seat_matches(pool_entry: Optional[Dict[str, Any]], lib_entry: Optional[Dict[str, Any]]) -> bool:
        if isinstance(pool_entry, dict) and pool_entry.get("archetype"):
            return (
                str(pool_entry["archetype"]).lower() in norm_allowed
                and float(pool_entry.get("overlap_frac", 0.0)) >= min_pool_overlap
            )
        if isinstance(lib_entry, dict) and lib_entry.get("archetype"):
            return str(lib_entry["archetype"]).lower() in norm_allowed
        return False

    s0 = _seat_matches(rec.get("pool_seat0_archetype"), rec.get("seat0_archetype"))
    s1 = _seat_matches(rec.get("pool_seat1_archetype"), rec.get("seat1_archetype"))
    return (s0 and s1) if match_mode == "both" else (s0 or s1)


def convert_and_verify(
    *,
    out_dir: Path = DEFAULT_RUN_DIR,
    sets_filter: Sequence[str] = ("EX13", "BT27"),
    require_observed_admissible: bool = True,
    require_full_admissible: bool = False,
    limit: Optional[int] = None,
    deck_pool_path: Optional[Path] = None,
    archetypes_filter: Optional[Sequence[str]] = None,
    match_mode: str = "either",
    min_pool_overlap: float = 0.55,
    control_dir: Optional[Path] = None,
    admissibility_path: Path = Path("data/card_admissibility.json"),
) -> Dict[str, Any]:
    manifest_path = out_dir / "manifest.json"
    if deck_pool_path is not None or not manifest_path.exists():
        manifest = classify_corpus(
            out_dir=out_dir,
            sets_filter=sets_filter,
            admissibility_path=admissibility_path,
            deck_pool_path=deck_pool_path,
            min_pool_overlap=min_pool_overlap,
        )
    else:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))

    allowed_archetypes: Optional[Set[str]] = None
    if archetypes_filter:
        allowed_archetypes = {a.strip() for a in archetypes_filter if a.strip()}
    elif deck_pool_path is not None:
        allowed_archetypes = set(load_training_pool_decks(deck_pool_path).keys())

    selected = []
    for rec in manifest.get("records", []):
        if rec.get("decode_error"):
            continue
        if sets_filter and not rec.get("matched_sets"):
            continue
        if require_full_admissible and not rec.get("full_admissible"):
            continue
        if require_observed_admissible and not rec.get("observed_admissible"):
            continue
        if not _record_matches_archetypes(
            rec,
            allowed_archetypes=allowed_archetypes,
            match_mode=match_mode,
            min_pool_overlap=min_pool_overlap,
        ):
            continue
        selected.append(rec)

    if limit is not None:
        selected = selected[:limit]

    traces_dir = out_dir / "traces"
    converted_dir = out_dir / "converted"
    traces_dir.mkdir(parents=True, exist_ok=True)
    converted_dir.mkdir(parents=True, exist_ok=True)
    # Remove stale converted JSONLs so parity_report reflects only the selected cohort.
    for old_jsonl in converted_dir.glob("*.jsonl"):
        old_jsonl.unlink()

    aegis_bin = _find_rust_binary("aegis-replay")
    dcgo_bin = _find_rust_binary("dcgo-replay")
    extractor = "code/tools/aegis-replay/extract/extract_aegis_trace.mjs"

    converted_count = 0
    failures: List[Dict[str, str]] = []
    for rec in selected:
        rid = rec["id"]
        trace_path = traces_dir / f"{rid}.trace.jsonl"
        out_path = converted_dir / f"{rid}.jsonl"
        try:
            subprocess.run(
                ["node", extractor, rec["file"], "--out", str(trace_path)],
                check=True,
                capture_output=True,
                text=True,
            )
            subprocess.run(
                [*aegis_bin, "--cards", "data/cards.json", "--input", str(trace_path), "--output", str(out_path)],
                check=True,
                capture_output=True,
                text=True,
            )
            converted_count += 1
        except subprocess.CalledProcessError as err:
            failures.append({"id": rid, "error": (err.stderr or err.stdout or str(err))[:400]})

    parity_report: Dict[str, Any] = {}
    report_path = out_dir / "parity_report.json"
    if converted_count > 0:
        res = subprocess.run(
            [*dcgo_bin, "--input", str(converted_dir), "--cards-json", "data/cards.json", "--output", str(report_path)],
            capture_output=True,
            text=True,
        )
        if report_path.exists():
            parity_report = json.loads(report_path.read_text(encoding="utf-8"))
        else:
            parity_report = {"returncode": res.returncode, "stderr": res.stderr[-800:]}

    control_report: Optional[Dict[str, Any]] = None
    if control_dir is not None and control_dir.exists():
        ctrl_path = out_dir / "control_parity_report.json"
        cres = subprocess.run(
            [*dcgo_bin, "--input", str(control_dir), "--cards-json", "data/cards.json", "--output", str(ctrl_path)],
            capture_output=True,
            text=True,
        )
        if ctrl_path.exists():
            control_report = json.loads(ctrl_path.read_text(encoding="utf-8"))
        else:
            control_report = {"returncode": cres.returncode, "stderr": cres.stderr[-800:]}

    out: Dict[str, Any] = {
        "selected": len(selected),
        "converted": converted_count,
        "conversion_failures": failures,
        "parity_report": parity_report,
    }
    if control_report is not None:
        out["control_report"] = control_report
    return out


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="Harvest, classify, convert, and verify Aegis public replays.")
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_fetch = sub.add_parser("fetch", help="Download public replays from Aegis")
    p_fetch.add_argument("--out-dir", type=Path, default=DEFAULT_RUN_DIR)
    p_fetch.add_argument("--format", default="standard", help="Format filter (standard, unlimited, all)")
    p_fetch.add_argument("--sets", default="EX13,BT27", help="Comma-separated set prefixes")
    p_fetch.add_argument("--max-downloads", type=int, default=None)
    p_fetch.add_argument("--only-icon-match", action="store_true")
    p_fetch.add_argument(
        "--max-consecutive-404",
        type=int,
        default=15,
        help="Stop early after this many consecutive 404s (0 = never stop early)",
    )
    p_fetch.add_argument(
        "--retry-unavailable",
        action="store_true",
        help="Re-attempt replay IDs previously recorded in unavailable_ids.json",
    )

    p_cls = sub.add_parser("classify", help="Classify partial/full decks & check engine admissibility")
    p_cls.add_argument("--out-dir", type=Path, default=DEFAULT_RUN_DIR)
    p_cls.add_argument("--sets", default="EX13,BT27")
    p_cls.add_argument("--deck-pool", type=Path, default=None, help="Training pool decks.json path")
    p_cls.add_argument("--min-pool-overlap", type=float, default=0.55)
    p_cls.add_argument("--admissibility", type=Path, default=Path("data/card_admissibility.json"))

    p_conv = sub.add_parser("convert", help="Convert filtered replays and run dcgo-replay verification")
    p_conv.add_argument("--out-dir", type=Path, default=DEFAULT_RUN_DIR)
    p_conv.add_argument("--sets", default="EX13,BT27")
    p_conv.add_argument("--require-full-admissible", action="store_true")
    p_conv.add_argument("--allow-blocked-observed", action="store_true")
    p_conv.add_argument("--limit", type=int, default=None)
    p_conv.add_argument("--deck-pool", type=Path, default=None, help="Filter to archetypes in training pool decks.json")
    p_conv.add_argument("--archetypes", default=None, help="Comma-separated archetype filter")
    p_conv.add_argument("--match-mode", choices=("either", "both"), default="either")
    p_conv.add_argument("--min-pool-overlap", type=float, default=0.55)
    p_conv.add_argument("--control-dir", type=Path, default=None, help="Optional DCGO replay directory as control")
    p_conv.add_argument("--admissibility", type=Path, default=Path("data/card_admissibility.json"))

    args = parser.parse_args(argv)
    sets = [s.strip() for s in args.sets.split(",") if s.strip()] if getattr(args, "sets", "") else []

    if args.cmd == "fetch":
        res = fetch_public_replays(
            out_dir=args.out_dir,
            format_filter=args.format,
            sets_filter=sets,
            max_downloads=args.max_downloads,
            only_icon_match=args.only_icon_match,
            max_consecutive_404=args.max_consecutive_404,
            retry_unavailable=args.retry_unavailable,
        )
        print(json.dumps(res, indent=2))
    elif args.cmd == "classify":
        res = classify_corpus(
            out_dir=args.out_dir,
            sets_filter=sets,
            admissibility_path=args.admissibility,
            deck_pool_path=args.deck_pool,
            min_pool_overlap=args.min_pool_overlap,
        )
        summary = {k: v for k, v in res.items() if k != "records"}
        print(json.dumps(summary, indent=2))
    elif args.cmd == "convert":
        archetypes = [a.strip() for a in args.archetypes.split(",") if a.strip()] if args.archetypes else None
        res = convert_and_verify(
            out_dir=args.out_dir,
            sets_filter=sets,
            require_observed_admissible=not args.allow_blocked_observed,
            require_full_admissible=args.require_full_admissible,
            limit=args.limit,
            deck_pool_path=args.deck_pool,
            archetypes_filter=archetypes,
            match_mode=args.match_mode,
            min_pool_overlap=args.min_pool_overlap,
            control_dir=args.control_dir,
            admissibility_path=args.admissibility,
        )
        print(json.dumps(res, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
