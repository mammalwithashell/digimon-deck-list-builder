"""Local-meta Field Builder for Architect v2.

Turns store/scene DigiLab tournament logs (plus optional manual Monday roster
overrides) into a deterministic, serializable ``MetaFieldSnapshot``:
  - Player-mixture room weighting (regulars' recency-decayed attendance and
    loyalty + empirical-Bayes Swiss top-table threat weighting)
  - Walk-in / meta-velocity prior so small store samples don't overfit
  - Per-archetype local decklist pools (up to M actual lists, not 1 static list)
  - 4-tier playable coverage fallback (Tier A exact local -> Tier B closest
    Jaccard local/scene -> Tier C deck_library.json -> Tier D drop + report)

No app SQLAlchemy DB or auth imports. DigiLab queries are lazy-imported from
``server.digilab_client`` only when live DB resolution is requested, and the
training gate is lazy-imported only when ``config.training_gate=True``.
"""

from __future__ import annotations

import hashlib
import json
import logging
import math
from collections import defaultdict
from dataclasses import asdict, dataclass, field
from datetime import date, datetime, timezone
from pathlib import Path
from typing import Any, Dict, Iterable, List, Mapping, Optional, Sequence, Set, Tuple

from data_paths import DECK_LIBRARY as _DECK_LIBRARY_PATH

logger = logging.getLogger(__name__)

FIELD_SCHEMA_VERSION = "architect-meta-field-v1"

_SOURCE_PREFERENCE: Dict[str, int] = {
    "digilab_api": 4,
    "dcg_nexus": 4,
    "digilab": 3,
    "digimonmeta": 2,
    "egman": 1,
}


# ---------------------------------------------------------------------------
# Dataclasses
# ---------------------------------------------------------------------------


@dataclass
class RosterConfirmEntry:
    """Manual Monday confirmation/override for a known player."""

    player_name: str
    archetype: str
    attendance_prob: float = 1.0
    deck_override: Optional[List[str]] = None

    @classmethod
    def from_dict(cls, d: Mapping[str, Any]) -> "RosterConfirmEntry":
        return cls(
            player_name=str(d["player_name"]),
            archetype=str(d["archetype"]),
            attendance_prob=float(d.get("attendance_prob", 1.0)),
            deck_override=list(d["deck_override"]) if d.get("deck_override") else None,
        )


@dataclass
class RosterOverride:
    """Optional manual Monday roster override payload."""

    exclude_players: List[str] = field(default_factory=list)
    confirm_players: List[RosterConfirmEntry] = field(default_factory=list)
    archetype_weight_overrides: Dict[str, float] = field(default_factory=dict)
    walkin_prior: Optional[float] = None

    @classmethod
    def from_dict(cls, d: Optional[Mapping[str, Any]]) -> "RosterOverride":
        if not d:
            return cls()
        return cls(
            exclude_players=[str(p) for p in d.get("exclude_players", ())],
            confirm_players=[
                entry if isinstance(entry, RosterConfirmEntry) else RosterConfirmEntry.from_dict(entry)
                for entry in d.get("confirm_players", ())
            ],
            archetype_weight_overrides={
                str(k): float(v) for k, v in (d.get("archetype_weight_overrides") or {}).items()
            },
            walkin_prior=float(d["walkin_prior"]) if d.get("walkin_prior") is not None else None,
        )

    @classmethod
    def from_json_file(cls, path: Path | str) -> "RosterOverride":
        data = json.loads(Path(path).read_text(encoding="utf-8"))
        return cls.from_dict(data)

    def to_dict(self) -> dict:
        return {
            "exclude_players": list(self.exclude_players),
            "confirm_players": [asdict(c) for c in self.confirm_players],
            "archetype_weight_overrides": dict(self.archetype_weight_overrides),
            "walkin_prior": self.walkin_prior,
        }


@dataclass
class FieldBuilderConfig:
    """Knobs controlling recency, Swiss threat weighting, walk-in prior, and fallbacks."""

    half_life_days: float = 21.0
    threat_weight: float = 0.30
    walkin_prior: float = 0.20
    format_start_date: Optional[str] = None
    pre_format_penalty: float = 0.15
    min_plays: int = 1
    max_lists_per_archetype: int = 5
    training_gate: bool = False
    reference_date: Optional[str] = None

    def to_dict(self) -> dict:
        return asdict(self)


@dataclass
class DeckPoolEntry:
    """One playable opponent decklist inside an archetype's local deck pool."""

    deck_id: str
    cards: List[str]
    weight: float
    source: str
    fallback_tier: str  # "tier_a_local" | "tier_b_closest_local" | "tier_c_library" | "manual_override" | "custom"
    player_name: Optional[str] = None
    event_date: Optional[str] = None
    placement: Optional[int] = None

    def to_dict(self) -> dict:
        return asdict(self)

    @classmethod
    def from_dict(cls, d: Mapping[str, Any]) -> "DeckPoolEntry":
        return cls(
            deck_id=str(d["deck_id"]),
            cards=[str(c) for c in d["cards"]],
            weight=float(d["weight"]),
            source=str(d.get("source", "")),
            fallback_tier=str(d.get("fallback_tier", "tier_c_library")),
            player_name=d.get("player_name"),
            event_date=d.get("event_date"),
            placement=d.get("placement"),
        )


@dataclass
class OpponentContributor:
    """A store regular contributing expected weight to an opponent archetype."""

    player_name: str
    attendance_prob: float
    archetype_prob: float
    threat_multiplier: float
    effective_weight: float
    is_override: bool = False

    def to_dict(self) -> dict:
        return asdict(self)

    @classmethod
    def from_dict(cls, d: Mapping[str, Any]) -> "OpponentContributor":
        return cls(
            player_name=str(d["player_name"]),
            attendance_prob=float(d["attendance_prob"]),
            archetype_prob=float(d["archetype_prob"]),
            threat_multiplier=float(d["threat_multiplier"]),
            effective_weight=float(d["effective_weight"]),
            is_override=bool(d.get("is_override", False)),
        )


@dataclass
class OpponentSlot:
    """One expected opponent archetype in Monday's local field."""

    archetype: str
    weight: float
    raw_attendance_share: float
    threat_adjusted_share: float
    walkin_share: float
    meta_velocity: float
    list_variance: float
    deck_pool: List[DeckPoolEntry] = field(default_factory=list)
    contributors: List[OpponentContributor] = field(default_factory=list)
    opponent_pilot_hint: Optional[str] = None

    def to_dict(self) -> dict:
        return {
            "archetype": self.archetype,
            "weight": self.weight,
            "raw_attendance_share": self.raw_attendance_share,
            "threat_adjusted_share": self.threat_adjusted_share,
            "walkin_share": self.walkin_share,
            "meta_velocity": self.meta_velocity,
            "list_variance": self.list_variance,
            "deck_pool": [e.to_dict() for e in self.deck_pool],
            "contributors": [c.to_dict() for c in self.contributors],
            "opponent_pilot_hint": self.opponent_pilot_hint,
        }

    @classmethod
    def from_dict(cls, d: Mapping[str, Any]) -> "OpponentSlot":
        return cls(
            archetype=str(d["archetype"]),
            weight=float(d["weight"]),
            raw_attendance_share=float(d.get("raw_attendance_share", d["weight"])),
            threat_adjusted_share=float(d.get("threat_adjusted_share", d["weight"])),
            walkin_share=float(d.get("walkin_share", 0.0)),
            meta_velocity=float(d.get("meta_velocity", 0.0)),
            list_variance=float(d.get("list_variance", 0.0)),
            deck_pool=[DeckPoolEntry.from_dict(e) for e in d.get("deck_pool", ())],
            contributors=[OpponentContributor.from_dict(c) for c in d.get("contributors", ())],
            opponent_pilot_hint=d.get("opponent_pilot_hint"),
        )


@dataclass
class FallbackSubstitution:
    """Audit entry when an unplayable local decklist fell back to Tier B or C."""

    archetype: str
    player_name: Optional[str]
    original_event_date: Optional[str]
    missing_cards: List[str]
    fallback_tier: str
    replacement_deck_id: str
    jaccard_similarity: Optional[float] = None

    def to_dict(self) -> dict:
        return asdict(self)

    @classmethod
    def from_dict(cls, d: Mapping[str, Any]) -> "FallbackSubstitution":
        return cls(
            archetype=str(d["archetype"]),
            player_name=d.get("player_name"),
            original_event_date=d.get("original_event_date"),
            missing_cards=[str(c) for c in d.get("missing_cards", ())],
            fallback_tier=str(d["fallback_tier"]),
            replacement_deck_id=str(d["replacement_deck_id"]),
            jaccard_similarity=d.get("jaccard_similarity"),
        )


@dataclass
class FieldCoverageReport:
    """Transparent audit of local-list coverage, fallbacks, and dropped weight."""

    total_raw_weight: float
    covered_weight: float
    dropped_meta_share: float
    exact_local_share: float
    fallback_substitutions: List[FallbackSubstitution] = field(default_factory=list)
    dropped_archetypes: List[Dict[str, Any]] = field(default_factory=list)

    def to_dict(self) -> dict:
        return {
            "total_raw_weight": self.total_raw_weight,
            "covered_weight": self.covered_weight,
            "dropped_meta_share": self.dropped_meta_share,
            "exact_local_share": self.exact_local_share,
            "fallback_substitutions": [s.to_dict() for s in self.fallback_substitutions],
            "dropped_archetypes": list(self.dropped_archetypes),
        }

    @classmethod
    def from_dict(cls, d: Mapping[str, Any]) -> "FieldCoverageReport":
        return cls(
            total_raw_weight=float(d.get("total_raw_weight", 0.0)),
            covered_weight=float(d.get("covered_weight", 0.0)),
            dropped_meta_share=float(d.get("dropped_meta_share", 0.0)),
            exact_local_share=float(d.get("exact_local_share", 0.0)),
            fallback_substitutions=[
                FallbackSubstitution.from_dict(s) for s in d.get("fallback_substitutions", ())
            ],
            dropped_archetypes=list(d.get("dropped_archetypes", ())),
        )


@dataclass
class MetaFieldSnapshot:
    """Self-contained, deterministic representation of Monday's expected field."""

    source: str  # "digilab" | "deck_library" | "custom"
    store_name: str
    store_id: Optional[int]
    since_date: Optional[str]
    generated_at: str
    params: Dict[str, Any]
    opponents: List[OpponentSlot]
    coverage: FieldCoverageReport
    schema_version: str = FIELD_SCHEMA_VERSION

    def to_dict(self) -> dict:
        return {
            "schema_version": self.schema_version,
            "source": self.source,
            "store_name": self.store_name,
            "store_id": self.store_id,
            "since_date": self.since_date,
            "generated_at": self.generated_at,
            "params": dict(self.params),
            "opponents": [o.to_dict() for o in self.opponents],
            "coverage": self.coverage.to_dict(),
        }

    @classmethod
    def from_dict(cls, d: Mapping[str, Any]) -> "MetaFieldSnapshot":
        return cls(
            schema_version=str(d.get("schema_version", FIELD_SCHEMA_VERSION)),
            source=str(d.get("source", "custom")),
            store_name=str(d.get("store_name", "")),
            store_id=d.get("store_id"),
            since_date=d.get("since_date"),
            generated_at=str(d.get("generated_at", "")),
            params=dict(d.get("params") or {}),
            opponents=[OpponentSlot.from_dict(o) for o in d.get("opponents", ())],
            coverage=FieldCoverageReport.from_dict(d.get("coverage") or {}),
        )

    def to_json(self, *, indent: Optional[int] = 2) -> str:
        return json.dumps(self.to_dict(), indent=indent)

    @classmethod
    def from_json(cls, raw: str) -> "MetaFieldSnapshot":
        return cls.from_dict(json.loads(raw))

    def to_simulator_opponents(self) -> List[Tuple[List[str], float]]:
        """Flatten to legacy ``[(deck_ids, weight)]`` list for ``DeckSimulator.evaluate_deck``."""
        out: List[Tuple[List[str], float]] = []
        for slot in self.opponents:
            if not slot.deck_pool:
                continue
            pool_w_sum = sum(e.weight for e in slot.deck_pool) or 1.0
            for entry in slot.deck_pool:
                out.append((list(entry.cards), slot.weight * (entry.weight / pool_w_sum)))
        return out

    def to_meta_config(self) -> dict:
        """Convert to ``MetaOptimizer``-compatible ``{"archetypes": ...}`` dict."""
        return {
            "archetypes": {
                slot.archetype: {"local_meta_share": slot.weight}
                for slot in self.opponents
            }
        }


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------


def _parse_iso_date(raw: Optional[str]) -> Optional[date]:
    if not raw:
        return None
    try:
        return date.fromisoformat(str(raw)[:10])
    except ValueError:
        return None


def _recency_weight(
    event_date_str: Optional[str],
    ref_date: date,
    half_life_days: float,
    format_start: Optional[date] = None,
    pre_format_penalty: float = 0.15,
) -> float:
    ev_date = _parse_iso_date(event_date_str)
    if ev_date is None:
        return 0.5
    age_days = max(0, (ref_date - ev_date).days)
    w = 2.0 ** (-age_days / max(half_life_days, 1.0))
    if format_start is not None and ev_date < format_start:
        w *= pre_format_penalty
    return w


def _deck_fingerprint(cards: Sequence[str]) -> str:
    canonical = "\n".join(sorted(cards))
    return hashlib.sha256(canonical.encode("utf-8")).hexdigest()[:12]


def _jaccard_cards(a: Sequence[str], b: Sequence[str]) -> float:
    sa, sb = set(a), set(b)
    union = sa | sb
    if not union:
        return 0.0
    return len(sa & sb) / len(union)


def _mean_pairwise_jaccard_distance(decks: Sequence[Sequence[str]]) -> float:
    if len(decks) < 2:
        return 0.0
    dists: List[float] = []
    for i in range(len(decks)):
        for j in range(i + 1, len(decks)):
            dists.append(1.0 - _jaccard_cards(decks[i], decks[j]))
    return sum(dists) / len(dists)


def _digilab_json_to_flat_cards(decklist_json: Mapping[str, Any]) -> List[str]:
    """Convert DigiLab structured decklist JSON into a flat card-ID list."""
    cards: List[str] = []
    for category in ("egg", "digimon", "tamer", "option"):
        for entry in decklist_json.get(category, ()) or ():
            if isinstance(entry, str):
                cid = entry.strip()
                if cid:
                    cards.append(cid)
                continue
            if not isinstance(entry, Mapping):
                continue
            count = int(entry.get("count", 0) or 0)
            if count <= 0:
                continue
            set_code = str(entry.get("set", "")).strip()
            number = str(entry.get("number", "")).strip()
            if set_code and number:
                cid = f"{set_code}-{number}"
            else:
                cid = str(entry.get("card_id") or entry.get("id") or "").strip()
            if cid:
                cards.extend([cid] * count)
    return cards


def _parse_library_decklist(entry: Mapping[str, Any]) -> List[str]:
    raw = entry.get("decklist", "[]")
    if isinstance(raw, str):
        try:
            parsed = json.loads(raw)
        except json.JSONDecodeError:
            return []
    elif isinstance(raw, list):
        parsed = raw
    else:
        return []
    return [str(c) for c in parsed if c]


def _load_deck_library(deck_library_path: Optional[Path | str] = None) -> dict:
    p = Path(deck_library_path) if deck_library_path is not None else _DECK_LIBRARY_PATH
    if not p.exists():
        return {"archetypes": {}}
    return json.loads(p.read_text(encoding="utf-8"))


def _get_allowed_card_ids(
    implemented_cards: Optional[Set[str]],
    training_gate: bool,
) -> Set[str]:
    if implemented_cards is None:
        from digimon_engine import load_implemented_card_ids

        allowed = set(load_implemented_card_ids())
    else:
        allowed = set(implemented_cards)

    if training_gate:
        from digimon_gym.agents.architect_admission import (
            admissible_card_ids,
            require_training_gate,
        )

        require_training_gate()
        allowed = admissible_card_ids(allowed)
    return allowed


def _missing_cards(cards: Sequence[str], allowed: Set[str]) -> List[str]:
    return sorted({c for c in cards if c not in allowed})


# ---------------------------------------------------------------------------
# 4-tier deck pool resolution
# ---------------------------------------------------------------------------


def resolve_archetype_deck_pool(
    archetype: str,
    *,
    local_records: Sequence[Any],
    scene_records: Sequence[Any],
    library_archetypes: Mapping[str, Any],
    allowed_cards: Set[str],
    ref_date: date,
    config: FieldBuilderConfig,
    manual_override_decks: Sequence[Tuple[str, List[str], float]] = (),
) -> Tuple[List[DeckPoolEntry], List[FallbackSubstitution], float]:
    """Resolve up to ``config.max_lists_per_archetype`` playable decklists.

    Returns ``(deck_pool, substitutions, exact_local_fraction)``.
    """
    substitutions: List[FallbackSubstitution] = []
    pool_entries: List[DeckPoolEntry] = []
    exact_local_weight = 0.0
    total_entry_weight = 0.0

    # Prepare candidate playable local & scene records for Tier A and Tier B lookup
    playable_local: List[Tuple[List[str], float, Any]] = []
    unplayable_local: List[Tuple[List[str], float, List[str], Any]] = []

    for rec in local_records:
        dl_json = getattr(rec, "decklist_json", None)
        if dl_json is None and isinstance(rec, Mapping):
            dl_json = rec.get("decklist_json")
        if not isinstance(dl_json, Mapping):
            continue
        cards = _digilab_json_to_flat_cards(dl_json)
        if not cards:
            continue
        ev_date = getattr(rec, "event_date", None) if not isinstance(rec, Mapping) else rec.get("event_date")
        rec_w = _recency_weight(
            ev_date,
            ref_date,
            config.half_life_days,
            _parse_iso_date(config.format_start_date),
            config.pre_format_penalty,
        )
        placement = getattr(rec, "placement", None) if not isinstance(rec, Mapping) else rec.get("placement")
        place_boost = 1.25 if (placement is not None and placement <= 4) else 1.0
        w = rec_w * place_boost
        missing = _missing_cards(cards, allowed_cards)
        if not missing:
            playable_local.append((cards, w, rec))
        else:
            unplayable_local.append((cards, w, missing, rec))

    playable_scene: List[Tuple[List[str], float, Any]] = []
    for rec in scene_records:
        dl_json = getattr(rec, "decklist_json", None)
        if dl_json is None and isinstance(rec, Mapping):
            dl_json = rec.get("decklist_json")
        if not isinstance(dl_json, Mapping):
            continue
        cards = _digilab_json_to_flat_cards(dl_json)
        if not cards:
            continue
        if not _missing_cards(cards, allowed_cards):
            ev_date = getattr(rec, "event_date", None) if not isinstance(rec, Mapping) else rec.get("event_date")
            rec_w = _recency_weight(
                ev_date,
                ref_date,
                config.half_life_days,
                _parse_iso_date(config.format_start_date),
                config.pre_format_penalty,
            )
            playable_scene.append((cards, rec_w, rec))

    # Manual player deck overrides first (if playable)
    for player_name, cards, w in manual_override_decks:
        missing = _missing_cards(cards, allowed_cards)
        if not missing and cards:
            deck_id = f"override_{_deck_fingerprint(cards)}"
            pool_entries.append(
                DeckPoolEntry(
                    deck_id=deck_id,
                    cards=list(cards),
                    weight=w,
                    source="manual_override",
                    fallback_tier="manual_override",
                    player_name=player_name,
                )
            )
            exact_local_weight += w
            total_entry_weight += w
        elif cards:
            unplayable_local.append((list(cards), w, missing, {"player_name": player_name, "event_date": None}))

    # Tier A: exact playable local lists (deduplicated by deck fingerprint, summing weight)
    by_fp: Dict[str, DeckPoolEntry] = {}
    for cards, w, rec in playable_local:
        fp = _deck_fingerprint(cards)
        pname = getattr(rec, "player_name", None) if not isinstance(rec, Mapping) else rec.get("player_name")
        ev_date = getattr(rec, "event_date", None) if not isinstance(rec, Mapping) else rec.get("event_date")
        placement = getattr(rec, "placement", None) if not isinstance(rec, Mapping) else rec.get("placement")
        if fp in by_fp:
            by_fp[fp].weight += w
        else:
            by_fp[fp] = DeckPoolEntry(
                deck_id=f"local_{fp}",
                cards=cards,
                weight=w,
                source="digilab",
                fallback_tier="tier_a_local",
                player_name=pname,
                event_date=ev_date,
                placement=placement,
            )
        exact_local_weight += w
        total_entry_weight += w

    # Tier B: substitute unplayable local lists using closest Jaccard playable local/scene list
    tier_b_candidates: List[Tuple[List[str], float, str, Optional[str], Optional[str], Optional[int]]] = []
    for cards, w, rec in playable_local:
        pname = getattr(rec, "player_name", None) if not isinstance(rec, Mapping) else rec.get("player_name")
        ev_date = getattr(rec, "event_date", None) if not isinstance(rec, Mapping) else rec.get("event_date")
        placement = getattr(rec, "placement", None) if not isinstance(rec, Mapping) else rec.get("placement")
        tier_b_candidates.append((cards, w, f"local_{_deck_fingerprint(cards)}", pname, ev_date, placement))
    for cards, w, rec in playable_scene:
        pname = getattr(rec, "player_name", None) if not isinstance(rec, Mapping) else rec.get("player_name")
        ev_date = getattr(rec, "event_date", None) if not isinstance(rec, Mapping) else rec.get("event_date")
        placement = getattr(rec, "placement", None) if not isinstance(rec, Mapping) else rec.get("placement")
        tier_b_candidates.append((cards, w, f"scene_{_deck_fingerprint(cards)}", pname, ev_date, placement))

    # Tier C candidates from deck_library.json
    tier_c_candidates: List[Tuple[int, List[str], str]] = []
    lib_arch = library_archetypes.get(archetype) or {}
    for entry in lib_arch.get("decklists", ()) or ():
        cards = _parse_library_decklist(entry)
        if not cards or _missing_cards(cards, allowed_cards):
            continue
        src = str(entry.get("source", ""))
        pref = _SOURCE_PREFERENCE.get(src, 0)
        tier_c_candidates.append((pref, cards, src or "deck_library"))
    tier_c_candidates.sort(key=lambda x: x[0], reverse=True)

    for cards, w, missing, rec in unplayable_local:
        pname = getattr(rec, "player_name", None) if not isinstance(rec, Mapping) else rec.get("player_name")
        ev_date = getattr(rec, "event_date", None) if not isinstance(rec, Mapping) else rec.get("event_date")
        if tier_b_candidates:
            best_b = max(
                tier_b_candidates,
                key=lambda cand: (_jaccard_cards(cards, cand[0]), cand[1]),
            )
            sim = _jaccard_cards(cards, best_b[0])
            fp = _deck_fingerprint(best_b[0])
            if fp in by_fp:
                by_fp[fp].weight += w
            else:
                by_fp[fp] = DeckPoolEntry(
                    deck_id=best_b[2],
                    cards=best_b[0],
                    weight=w,
                    source="digilab",
                    fallback_tier="tier_b_closest_local",
                    player_name=best_b[3],
                    event_date=best_b[4],
                    placement=best_b[5],
                )
            total_entry_weight += w
            substitutions.append(
                FallbackSubstitution(
                    archetype=archetype,
                    player_name=pname,
                    original_event_date=ev_date,
                    missing_cards=missing,
                    fallback_tier="tier_b_closest_local",
                    replacement_deck_id=best_b[2],
                    jaccard_similarity=round(sim, 4),
                )
            )
        elif tier_c_candidates:
            best_c = max(
                tier_c_candidates,
                key=lambda cand: (_jaccard_cards(cards, cand[1]), cand[0]),
            )
            sim = _jaccard_cards(cards, best_c[1])
            fp = _deck_fingerprint(best_c[1])
            did = f"lib_{fp}"
            if fp in by_fp:
                by_fp[fp].weight += w
            else:
                by_fp[fp] = DeckPoolEntry(
                    deck_id=did,
                    cards=best_c[1],
                    weight=w,
                    source=best_c[2],
                    fallback_tier="tier_c_library",
                )
            total_entry_weight += w
            substitutions.append(
                FallbackSubstitution(
                    archetype=archetype,
                    player_name=pname,
                    original_event_date=ev_date,
                    missing_cards=missing,
                    fallback_tier="tier_c_library",
                    replacement_deck_id=did,
                    jaccard_similarity=round(sim, 4),
                )
            )

    pool_entries.extend(by_fp.values())

    # If no local/override lists resolved at all, fall back cleanly to scene (Tier B) or library (Tier C)
    if not pool_entries:
        if playable_scene:
            playable_scene.sort(key=lambda x: x[1], reverse=True)
            for cards, w, rec in playable_scene[: config.max_lists_per_archetype]:
                ev_date = getattr(rec, "event_date", None) if not isinstance(rec, Mapping) else rec.get("event_date")
                pname = getattr(rec, "player_name", None) if not isinstance(rec, Mapping) else rec.get("player_name")
                pool_entries.append(
                    DeckPoolEntry(
                        deck_id=f"scene_{_deck_fingerprint(cards)}",
                        cards=cards,
                        weight=w,
                        source="digilab",
                        fallback_tier="tier_b_closest_local",
                        player_name=pname,
                        event_date=ev_date,
                    )
                )
                total_entry_weight += w
        elif tier_c_candidates:
            seen_fp: Set[str] = set()
            for pref, cards, src in tier_c_candidates:
                fp = _deck_fingerprint(cards)
                if fp in seen_fp:
                    continue
                seen_fp.add(fp)
                w = float(pref + 1)
                pool_entries.append(
                    DeckPoolEntry(
                        deck_id=f"lib_{fp}",
                        cards=cards,
                        weight=w,
                        source=src,
                        fallback_tier="tier_c_library",
                    )
                )
                total_entry_weight += w
                if len(pool_entries) >= config.max_lists_per_archetype:
                    break

    # Trim to top M lists by weight and normalize pool entry weights to sum to 1.0
    pool_entries.sort(key=lambda e: e.weight, reverse=True)
    pool_entries = pool_entries[: config.max_lists_per_archetype]
    w_sum = sum(e.weight for e in pool_entries)
    if w_sum > 0:
        for e in pool_entries:
            e.weight = e.weight / w_sum

    exact_frac = exact_local_weight / total_entry_weight if total_entry_weight > 0 else 0.0
    return pool_entries, substitutions, exact_frac


# ---------------------------------------------------------------------------
# Player-mixture Field Builder (pure / injectable for deterministic tests)
# ---------------------------------------------------------------------------


def build_field_from_data(
    *,
    store_name: str,
    store_id: Optional[int] = None,
    since_date: Optional[str] = None,
    scoped_archetypes: Mapping[str, Any],
    players: Sequence[Any] = (),
    meta_velocity: Optional[Mapping[str, float]] = None,
    scene_shares: Optional[Mapping[str, float]] = None,
    local_decklists: Optional[Mapping[str, Sequence[Any]]] = None,
    scene_decklists: Optional[Mapping[str, Sequence[Any]]] = None,
    exclude_archetypes: Iterable[str] = (),
    roster_override: Optional[RosterOverride] = None,
    config: Optional[FieldBuilderConfig] = None,
    deck_library: Optional[dict] = None,
    implemented_cards: Optional[Set[str]] = None,
    source: str = "digilab",
) -> MetaFieldSnapshot:
    """Build a ``MetaFieldSnapshot`` from structured DigiLab/store data."""
    cfg = config or FieldBuilderConfig()
    override = roster_override or RosterOverride()
    velocity_map = dict(meta_velocity or {})
    scene_map = dict(scene_shares or {})
    local_dl_map = dict(local_decklists or {})
    scene_dl_map = dict(scene_decklists or {})
    excluded_archs = {a.strip() for a in exclude_archetypes if a and a.strip()}
    excluded_players = {p.strip().lower() for p in override.exclude_players}

    ref_date = _parse_iso_date(cfg.reference_date) or datetime.now(timezone.utc).date()
    format_start = _parse_iso_date(cfg.format_start_date)

    allowed_cards = _get_allowed_card_ids(implemented_cards, cfg.training_gate)
    lib = deck_library if deck_library is not None else _load_deck_library()
    library_archetypes = lib.get("archetypes", {})

    # --- 1. Collect all distinct store event dates for recency-weighted attendance ---
    all_event_dates: Set[str] = set()
    for p in players:
        for res in getattr(p, "results", ()) or ():
            if res.event_date:
                all_event_dates.add(res.event_date)
    store_event_decay_denom = sum(
        _recency_weight(d, ref_date, cfg.half_life_days, format_start, cfg.pre_format_penalty)
        for d in all_event_dates
    )

    # --- 2. Compute per-player attendance, loyalty-smoothed deck dist, & empirical-Bayes threat ---
    confirm_by_name = {c.player_name.strip().lower(): c for c in override.confirm_players}

    player_records: List[Dict[str, Any]] = []
    raw_threats: List[float] = []

    for p in players:
        pname = str(getattr(p, "player_name", "")).strip()
        if not pname or pname.lower() in excluded_players:
            continue
        results = list(getattr(p, "results", ()) or ())
        if not results:
            continue

        # Distinct event dates attended
        distinct_dates = {r.event_date for r in results if r.event_date}
        if store_event_decay_denom > 0 and distinct_dates:
            num = sum(
                _recency_weight(d, ref_date, cfg.half_life_days, format_start, cfg.pre_format_penalty)
                for d in distinct_dates
            )
            p_attend = max(0.05, min(0.95, num / store_event_decay_denom))
        else:
            p_attend = max(0.05, min(0.95, len(results) / max(len(results) + 2, 4)))

        # Recency-weighted archetype distribution for this player
        arch_weights: Dict[str, float] = defaultdict(float)
        total_w = 0
        total_l = 0
        for r in results:
            rw = _recency_weight(
                r.event_date, ref_date, cfg.half_life_days, format_start, cfg.pre_format_penalty
            )
            arch_weights[r.archetype_name] += rw
            total_w += int(getattr(r, "wins", 0) or 0)
            total_l += int(getattr(r, "losses", 0) or 0)

        aw_sum = sum(arch_weights.values())
        if aw_sum <= 0:
            continue
        arch_probs = {a: v / aw_sum for a, v in arch_weights.items()}

        # Loyalty smoothing: loyal players (>= 70% primary) keep tighter focus on primary deck
        primary_arch, primary_share = max(arch_probs.items(), key=lambda x: x[1])
        if primary_share >= 0.70 and len(arch_probs) > 1:
            smoothed: Dict[str, float] = {}
            for a, prob in arch_probs.items():
                smoothed[a] = 0.85 * prob + (0.15 if a == primary_arch else 0.0)
            s_sum = sum(smoothed.values())
            arch_probs = {a: v / s_sum for a, v in smoothed.items()}

        # Empirical-Bayes shrunk WR over 6 pseudo-games at 0.50 WR
        shrunk_wr = (total_w + 3.0) / (total_w + total_l + 6.0)
        threat = shrunk_wr * math.sqrt(max(len(distinct_dates), len(results), 1))
        raw_threats.append(threat)

        # Manual override for an existing regular
        is_override = False
        override_deck = None
        if pname.lower() in confirm_by_name:
            conf = confirm_by_name.pop(pname.lower())
            p_attend = max(0.0, min(1.0, conf.attendance_prob))
            arch_probs = {conf.archetype: 1.0}
            override_deck = conf.deck_override
            is_override = True

        player_records.append(
            {
                "player_name": pname,
                "p_attend": p_attend,
                "arch_probs": arch_probs,
                "threat": threat,
                "is_override": is_override,
                "override_deck": override_deck,
            }
        )

    mean_threat = sum(raw_threats) / len(raw_threats) if raw_threats else 1.0

    # Add manually confirmed players not already present in DigiLab history
    for conf in confirm_by_name.values():
        player_records.append(
            {
                "player_name": conf.player_name,
                "p_attend": max(0.0, min(1.0, conf.attendance_prob)),
                "arch_probs": {conf.archetype: 1.0},
                "threat": mean_threat,
                "is_override": True,
                "override_deck": conf.deck_override,
            }
        )

    # --- 3. Aggregate player-mixture shares (raw & threat-adjusted) ---
    raw_player_arch: Dict[str, float] = defaultdict(float)
    threat_player_arch: Dict[str, float] = defaultdict(float)
    contributors_by_arch: Dict[str, List[OpponentContributor]] = defaultdict(list)
    override_decks_by_arch: Dict[str, List[Tuple[str, List[str], float]]] = defaultdict(list)

    gamma = max(0.0, min(0.5, cfg.threat_weight))
    for pr in player_records:
        mult = (1.0 - gamma) + gamma * (pr["threat"] / max(mean_threat, 1e-6))
        for arch, aprob in pr["arch_probs"].items():
            if arch in excluded_archs or aprob <= 0:
                continue
            raw_c = pr["p_attend"] * aprob
            eff_c = raw_c * mult
            raw_player_arch[arch] += raw_c
            threat_player_arch[arch] += eff_c
            contributors_by_arch[arch].append(
                OpponentContributor(
                    player_name=pr["player_name"],
                    attendance_prob=round(pr["p_attend"], 4),
                    archetype_prob=round(aprob, 4),
                    threat_multiplier=round(mult, 4),
                    effective_weight=eff_c,
                    is_override=pr["is_override"],
                )
            )
            if pr["override_deck"]:
                override_decks_by_arch[arch].append((pr["player_name"], pr["override_deck"], eff_c))

    has_player_signal = sum(threat_player_arch.values()) > 0
    alpha_walkin = (
        override.walkin_prior
        if override.walkin_prior is not None
        else (cfg.walkin_prior if has_player_signal else 1.0)
    )
    alpha_walkin = max(0.0, min(1.0, alpha_walkin))

    # --- 4. Walk-in / meta-velocity prior ---
    walkin_raw: Dict[str, float] = defaultdict(float)
    candidate_archs: Set[str] = (
        set(scoped_archetypes.keys())
        | set(threat_player_arch.keys())
        | set(override.archetype_weight_overrides.keys())
    )
    for arch in candidate_archs:
        if arch in excluded_archs:
            continue
        stats = scoped_archetypes.get(arch)
        store_share = 0.0
        times_played = 0
        if stats is not None:
            store_share = float(
                getattr(stats, "meta_share", None)
                if not isinstance(stats, Mapping)
                else stats.get("meta_share", stats.get("local_meta_share", stats.get("global_meta_share", 0.0)))
            )
            times_played = int(
                getattr(stats, "times_played", 0)
                if not isinstance(stats, Mapping)
                else stats.get("times_played", 0)
            )
        if stats is not None and times_played < cfg.min_plays and arch not in threat_player_arch:
            continue
        vel = float(velocity_map.get(arch, 0.0))
        scene_sh = float(scene_map.get(arch, 0.0))
        val = max(0.0, store_share + 0.5 * max(0.0, vel)) + 0.25 * max(0.0, scene_sh)
        if val > 0:
            walkin_raw[arch] = val

    # Normalize components before blending
    p_raw_sum = sum(raw_player_arch.values()) or 1.0
    p_threat_sum = sum(threat_player_arch.values()) or 1.0
    w_walkin_sum = sum(walkin_raw.values()) or 1.0

    blended_weights: Dict[str, float] = {}
    for arch in candidate_archs:
        if arch in excluded_archs:
            continue
        p_norm = threat_player_arch.get(arch, 0.0) / p_threat_sum if has_player_signal else 0.0
        w_norm = walkin_raw.get(arch, 0.0) / w_walkin_sum if walkin_raw else 0.0
        w_comb = (1.0 - alpha_walkin) * p_norm + alpha_walkin * w_norm
        if arch in override.archetype_weight_overrides:
            w_comb = max(0.0, float(override.archetype_weight_overrides[arch]))
        if w_comb > 0:
            blended_weights[arch] = w_comb

    total_raw_weight = sum(blended_weights.values())

    # --- 5. Resolve deck pools (Tier A -> B -> C -> D) & assemble coverage audit ---
    slots: List[OpponentSlot] = []
    all_subs: List[FallbackSubstitution] = []
    dropped_archetypes: List[Dict[str, Any]] = []
    covered_weight = 0.0
    exact_local_weighted_sum = 0.0

    for arch, w_raw in sorted(blended_weights.items(), key=lambda x: x[1], reverse=True):
        pool, subs, exact_frac = resolve_archetype_deck_pool(
            arch,
            local_records=local_dl_map.get(arch, ()),
            scene_records=scene_dl_map.get(arch, ()),
            library_archetypes=library_archetypes,
            allowed_cards=allowed_cards,
            ref_date=ref_date,
            config=cfg,
            manual_override_decks=override_decks_by_arch.get(arch, ()),
        )
        all_subs.extend(subs)
        if not pool:
            dropped_archetypes.append(
                {
                    "archetype": arch,
                    "raw_weight": round(w_raw / total_raw_weight, 4) if total_raw_weight > 0 else 0.0,
                    "reason": "no_playable_decklist",
                }
            )
            continue

        covered_weight += w_raw
        exact_local_weighted_sum += w_raw * exact_frac
        list_var = _mean_pairwise_jaccard_distance([e.cards for e in pool])

        # Normalize contributor effective weights for display
        contribs = sorted(
            contributors_by_arch.get(arch, ()),
            key=lambda c: c.effective_weight,
            reverse=True,
        )
        for c in contribs:
            c.effective_weight = round(c.effective_weight / p_threat_sum, 4) if has_player_signal else 0.0

        slots.append(
            OpponentSlot(
                archetype=arch,
                weight=w_raw,  # normalized below
                raw_attendance_share=raw_player_arch.get(arch, 0.0) / p_raw_sum if has_player_signal else 0.0,
                threat_adjusted_share=threat_player_arch.get(arch, 0.0) / p_threat_sum if has_player_signal else 0.0,
                walkin_share=walkin_raw.get(arch, 0.0) / w_walkin_sum if walkin_raw else 0.0,
                meta_velocity=float(velocity_map.get(arch, 0.0)),
                list_variance=round(list_var, 4),
                deck_pool=pool,
                contributors=contribs,
            )
        )

    # Renormalize surviving slots to sum to 1.0
    if covered_weight > 0:
        for slot in slots:
            slot.weight = slot.weight / covered_weight

    dropped_share = (
        max(0.0, (total_raw_weight - covered_weight) / total_raw_weight)
        if total_raw_weight > 0
        else 0.0
    )
    exact_local_share = (
        exact_local_weighted_sum / covered_weight if covered_weight > 0 else 0.0
    )

    coverage = FieldCoverageReport(
        total_raw_weight=round(total_raw_weight, 6),
        covered_weight=round(covered_weight, 6),
        dropped_meta_share=round(dropped_share, 4),
        exact_local_share=round(exact_local_share, 4),
        fallback_substitutions=all_subs,
        dropped_archetypes=dropped_archetypes,
    )

    return MetaFieldSnapshot(
        source=source,
        store_name=store_name,
        store_id=store_id,
        since_date=since_date,
        generated_at=datetime.now(timezone.utc).isoformat(),
        params={
            **cfg.to_dict(),
            "effective_walkin_prior": alpha_walkin,
            "has_player_signal": has_player_signal,
        },
        opponents=slots,
        coverage=coverage,
    )


# ---------------------------------------------------------------------------
# High-level builders (DigiLab, deck_library fallback, custom)
# ---------------------------------------------------------------------------


def build_store_field(
    *,
    store_name: Optional[str] = None,
    store_id: Optional[int] = None,
    scene_id: Optional[int] = None,
    since_date: Optional[str] = None,
    event_type: Optional[str] = None,
    exclude_archetypes: Iterable[str] = (),
    roster_override: Optional[RosterOverride] = None,
    config: Optional[FieldBuilderConfig] = None,
    deck_library: Optional[dict] = None,
    implemented_cards: Optional[Set[str]] = None,
) -> MetaFieldSnapshot:
    """Query DigiLab for store/scene data and construct a ``MetaFieldSnapshot``."""
    from server.digilab_client import (
        get_decklists_for_archetype,
        get_meta_over_time,
        get_player_history,
        get_scoped_meta,
        list_stores,
    )

    cfg = config or FieldBuilderConfig()
    resolved_store_name = store_name or ""
    resolved_store_id = store_id
    resolved_scene_id = scene_id

    if resolved_store_id is None and resolved_scene_id is None:
        if not store_name:
            raise ValueError("Must provide store_name, store_id, or scene_id")
        all_stores = list_stores(min_tournaments=0)
        by_name = {s.name.lower(): s for s in all_stores}
        match = by_name.get(store_name.lower())
        if match is None:
            raise ValueError(f"Store not found in DigiLab: {store_name!r}")
        resolved_store_id = match.store_id
        resolved_store_name = match.name
        resolved_scene_id = match.scene_id

    scope_kwargs: Dict[str, Any] = {
        "since_date": since_date,
        "event_type": event_type,
    }
    if resolved_store_id is not None:
        scope_kwargs["store_ids"] = [resolved_store_id]
    else:
        scope_kwargs["scene_id"] = resolved_scene_id

    scoped = get_scoped_meta(**scope_kwargs)
    players = get_player_history(**scope_kwargs)

    # Meta velocity across 3 time buckets
    velocity: Dict[str, float] = {}
    try:
        periods = get_meta_over_time(**scope_kwargs, periods=3)
        if len(periods) >= 2:
            first, last = periods[0].archetypes, periods[-1].archetypes
            for arch in set(first) | set(last):
                s0 = first[arch].meta_share if arch in first else 0.0
                s1 = last[arch].meta_share if arch in last else 0.0
                velocity[arch] = s1 - s0
    except Exception:
        logger.debug("Meta velocity query failed; continuing without velocity", exc_info=True)

    # Scene-level meta & decklists for walk-in prior & Tier B fallback
    scene_shares: Dict[str, float] = {}
    if resolved_scene_id is not None and resolved_store_id is not None:
        try:
            scene_meta = get_scoped_meta(
                scene_id=resolved_scene_id,
                since_date=since_date,
                event_type=event_type,
            )
            scene_shares = {a: s.meta_share for a, s in scene_meta.archetypes.items()}
        except Exception:
            logger.debug("Scene meta query failed; continuing without scene prior", exc_info=True)

    # Fetch local (and optional scene) decklists for active archetypes
    excluded = set(exclude_archetypes)
    active_archs = [a for a in scoped.archetypes if a not in excluded]
    if roster_override:
        for c in roster_override.confirm_players:
            if c.archetype not in active_archs and c.archetype not in excluded:
                active_archs.append(c.archetype)

    local_decklists: Dict[str, list] = {}
    scene_decklists: Dict[str, list] = {}
    for arch in active_archs:
        try:
            local_decklists[arch] = get_decklists_for_archetype(arch, **scope_kwargs)
        except Exception:
            local_decklists[arch] = []
        if resolved_scene_id is not None and resolved_store_id is not None:
            try:
                scene_decklists[arch] = get_decklists_for_archetype(
                    arch,
                    scene_id=resolved_scene_id,
                    since_date=since_date,
                    event_type=event_type,
                )
            except Exception:
                scene_decklists[arch] = []

    return build_field_from_data(
        store_name=resolved_store_name or f"Scene {resolved_scene_id}",
        store_id=resolved_store_id,
        since_date=since_date,
        scoped_archetypes=scoped.archetypes,
        players=players,
        meta_velocity=velocity,
        scene_shares=scene_shares,
        local_decklists=local_decklists,
        scene_decklists=scene_decklists,
        exclude_archetypes=exclude_archetypes,
        roster_override=roster_override,
        config=cfg,
        deck_library=deck_library,
        implemented_cards=implemented_cards,
        source="digilab",
    )


def build_field_from_library(
    *,
    exclude_archetypes: Iterable[str] = (),
    min_meta_share: float = 0.005,
    roster_override: Optional[RosterOverride] = None,
    config: Optional[FieldBuilderConfig] = None,
    deck_library: Optional[dict] = None,
    implemented_cards: Optional[Set[str]] = None,
) -> MetaFieldSnapshot:
    """Offline fallback Field Builder reading global shares from ``deck_library.json``."""
    cfg = config or FieldBuilderConfig(walkin_prior=1.0, min_plays=0)
    lib = deck_library if deck_library is not None else _load_deck_library()
    scoped_archetypes: Dict[str, dict] = {}
    for arch_name, arch_data in (lib.get("archetypes") or {}).items():
        stats = arch_data.get("stats") or {}
        share = float(stats.get("meta_share", 0.0) or 0.0)
        if share >= min_meta_share:
            scoped_archetypes[arch_name] = {
                "meta_share": share,
                "times_played": int(stats.get("times_played", 1) or 1),
            }

    return build_field_from_data(
        store_name="Global Deck Library",
        store_id=None,
        since_date=None,
        scoped_archetypes=scoped_archetypes,
        players=(),
        exclude_archetypes=exclude_archetypes,
        roster_override=roster_override,
        config=cfg,
        deck_library=lib,
        implemented_cards=implemented_cards,
        source="deck_library",
    )


def build_field_from_custom(
    custom_opponents: Sequence[Mapping[str, Any]],
    *,
    label: str = "Custom Meta",
    config: Optional[FieldBuilderConfig] = None,
    implemented_cards: Optional[Set[str]] = None,
) -> MetaFieldSnapshot:
    """Build a ``MetaFieldSnapshot`` from explicit user-supplied opponent decklists.

    Each entry in *custom_opponents*: ``{"archetype": str, "weight": float, "deck": List[str]}``
    (or ``"decks": List[List[str]]``).
    """
    cfg = config or FieldBuilderConfig()
    allowed_cards = _get_allowed_card_ids(implemented_cards, cfg.training_gate)

    slots: List[OpponentSlot] = []
    dropped: List[Dict[str, Any]] = []
    total_raw = 0.0
    covered = 0.0

    for item in custom_opponents:
        arch = str(item.get("archetype", "Custom"))
        w = float(item.get("weight", 1.0))
        if w <= 0:
            continue
        total_raw += w
        raw_decks = item.get("decks") or ([item["deck"]] if item.get("deck") else [])
        entries: List[DeckPoolEntry] = []
        for cards in raw_decks:
            card_list = [str(c) for c in cards]
            if card_list and not _missing_cards(card_list, allowed_cards):
                entries.append(
                    DeckPoolEntry(
                        deck_id=f"custom_{_deck_fingerprint(card_list)}",
                        cards=card_list,
                        weight=1.0,
                        source="custom",
                        fallback_tier="custom",
                    )
                )
        if not entries:
            dropped.append({"archetype": arch, "raw_weight": w, "reason": "no_playable_decklist"})
            continue
        for e in entries:
            e.weight /= len(entries)
        covered += w
        slots.append(
            OpponentSlot(
                archetype=arch,
                weight=w,
                raw_attendance_share=w,
                threat_adjusted_share=w,
                walkin_share=0.0,
                meta_velocity=0.0,
                list_variance=round(_mean_pairwise_jaccard_distance([e.cards for e in entries]), 4),
                deck_pool=entries,
            )
        )

    if covered > 0:
        for slot in slots:
            slot.weight /= covered
            slot.raw_attendance_share /= total_raw
            slot.threat_adjusted_share /= total_raw

    coverage = FieldCoverageReport(
        total_raw_weight=round(total_raw, 6),
        covered_weight=round(covered, 6),
        dropped_meta_share=round(max(0.0, (total_raw - covered) / total_raw), 4) if total_raw > 0 else 0.0,
        exact_local_share=1.0 if slots else 0.0,
        dropped_archetypes=dropped,
    )
    return MetaFieldSnapshot(
        source="custom",
        store_name=label,
        store_id=None,
        since_date=None,
        generated_at=datetime.now(timezone.utc).isoformat(),
        params=cfg.to_dict(),
        opponents=slots,
        coverage=coverage,
    )
