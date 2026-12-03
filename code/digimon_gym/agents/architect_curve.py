"""Analytical hypergeometric deck-curve and consistency engine for Architect v2.

Computes exact closed-form opening-hand, 1-mulligan, color-matched digivolution
chain, option color-requirement, and reveal-top-k searcher hit/whiff metrics
from ``data/cards.json``. Pure Python + NumPy (no engine/PyTorch/DB imports),
running in < 0.5 ms per deck so per-swap ``delta_curve`` calculations are instant.

Addresses the core limitation of ``SharedCardEncoder``: learned card embeddings
capture *in-game tactical roles*, whereas opening-hand mulligan consistency and
Lv.3 -> 4 -> 5 curve reachability are strongly nonlinear hypergeometric functions
of integer card counts.
"""

from __future__ import annotations

import json
import math
import re
from collections import Counter
from dataclasses import asdict, dataclass, field
from functools import lru_cache
from pathlib import Path
from typing import Any, Dict, Iterable, List, Mapping, Optional, Sequence, Set, Tuple

import numpy as np

CURVE_DIM = 32

# Exact integer enums from data/cards.json
KIND_DIGIMON = 0
KIND_TAMER = 1
KIND_OPTION = 2
KIND_DIGI_EGG = 3
KIND_TOKEN = 4
KIND_DUAL = 5

COLOR_NAME_TO_IDX: Dict[str, int] = {
    "red": 0,
    "blue": 1,
    "yellow": 2,
    "green": 3,
    "white": 4,
    "black": 5,
    "purple": 6,
}

_REVEAL_TOP_RE = re.compile(r"reveal the top (\d+) cards? of your deck", re.IGNORECASE)
_STOP_CLAUSE_RE = re.compile(
    r"(?:place the (?:rest|remaining)|trash the (?:rest|remaining)|return the (?:rest|remaining))",
    re.IGNORECASE,
)
_BRACKET_TRAIT_RE = re.compile(
    r"\[([^\]]+)\]\s*(?:or\s*\[([^\]]+)\]\s*)?trait", re.IGNORECASE
)
_IN_TRAITS_RE = re.compile(
    r"\[([^\]]+)\]\s*in (?:one of )?its traits", re.IGNORECASE
)
_IN_NAME_RE = re.compile(r"\[([^\]]+)\]\s*in its name", re.IGNORECASE)
_EXACT_NAME_RE = re.compile(
    r"(?:add|play|digivolve[^.]{0,30}into)\s+(?:up to\s+)?\d+\s+\[([^\]]+)\]",
    re.IGNORECASE,
)
_LEVEL_RANGE_RE = re.compile(r"level\s+(\d+)\s+or\s+(\d+)", re.IGNORECASE)
_LEVEL_HIGHER_RE = re.compile(r"level\s+(\d+)\s+or\s+higher", re.IGNORECASE)
_LEVEL_LOWER_RE = re.compile(r"level\s+(\d+)\s+or\s+lower", re.IGNORECASE)
_LEVEL_EXACT_RE = re.compile(r"level\s+(\d+)", re.IGNORECASE)
_FLOODGATE_OR_REMOVAL_RE = re.compile(
    r"(?:can't play|cannot play|can't gain memory|cannot gain memory|"
    r"can't reduce|cannot reduce|delete\s+\d|de-digivolve|return\s+\d|"
    r"-\d{3,5}\s*dp|bottom of (?:its|their) owner)",
    re.IGNORECASE,
)


# ---------------------------------------------------------------------------
# Card database loader (cached)
# ---------------------------------------------------------------------------


def _default_cards_json_path() -> Path:
    try:
        from data_paths import CARDS_JSON

        p = Path(CARDS_JSON)
        if p.is_file():
            return p
    except Exception:
        pass
    here = Path(__file__).resolve()
    for parent in here.parents:
        candidate = parent / "data" / "cards.json"
        if candidate.is_file():
            return candidate
    raise FileNotFoundError("Could not locate data/cards.json")


@lru_cache(maxsize=4)
def _load_cards_json_cached(path_str: str) -> Dict[str, dict]:
    raw = json.loads(Path(path_str).read_text(encoding="utf-8"))
    if isinstance(raw, dict):
        return raw
    return {str(entry["card_id"]): entry for entry in raw if isinstance(entry, dict) and "card_id" in entry}


def load_cards_db(cards_json_path: Optional[Path | str] = None) -> Dict[str, dict]:
    """Load and cache ``data/cards.json`` keyed by ``card_id``."""
    p = Path(cards_json_path) if cards_json_path is not None else _default_cards_json_path()
    return _load_cards_json_cached(str(p.resolve()))


# ---------------------------------------------------------------------------
# Exact hypergeometric & Digimon 1-mulligan combinatorics
# ---------------------------------------------------------------------------


def hypergeom_zero(n_pop: int, n_succ: int, n_draw: int) -> float:
    """Exact probability of drawing 0 successes in *n_draw* without replacement."""
    if n_pop <= 0 or n_draw <= 0:
        return 1.0
    n_succ = max(0, min(n_succ, n_pop))
    n_draw = min(n_draw, n_pop)
    n_fail = n_pop - n_succ
    if n_fail < n_draw:
        return 0.0
    return math.comb(n_fail, n_draw) / math.comb(n_pop, n_draw)


def hypergeom_pmf(n_pop: int, n_succ: int, n_draw: int, k: int) -> float:
    """Exact hypergeometric probability P(X = k)."""
    if n_pop <= 0 or n_draw <= 0:
        return 1.0 if k == 0 else 0.0
    n_succ = max(0, min(n_succ, n_pop))
    n_draw = min(n_draw, n_pop)
    if k < 0 or k > n_succ or k > n_draw or (n_draw - k) > (n_pop - n_succ):
        return 0.0
    return (
        math.comb(n_succ, k) * math.comb(n_pop - n_succ, n_draw - k)
    ) / math.comb(n_pop, n_draw)


def hypergeom_at_least(n_pop: int, n_succ: int, n_draw: int, r: int = 1) -> float:
    """Exact probability P(X >= r) in *n_draw* draws without replacement."""
    if r <= 0:
        return 1.0
    if n_pop <= 0 or n_draw <= 0 or n_succ < r:
        return 0.0
    n_succ = min(n_succ, n_pop)
    n_draw = min(n_draw, n_pop)
    if r == 1:
        return 1.0 - hypergeom_zero(n_pop, n_succ, n_draw)
    upper = min(n_succ, n_draw)
    if upper < r:
        return 0.0
    denom = math.comb(n_pop, n_draw)
    total = 0
    n_fail = n_pop - n_succ
    for k in range(r, upper + 1):
        rem = n_draw - k
        if rem <= n_fail:
            total += math.comb(n_succ, k) * math.comb(n_fail, rem)
    return min(1.0, max(0.0, total / denom))


def mulligan_hit(n_pop: int, n_succ: int, hand_size: int = 5) -> float:
    """Exact probability of hitting >= 1 success under Digimon's single 5-card mulligan.

    Digimon redraws 5 fresh cards from the full reshuffled 50-card deck if the
    initial 5 misses: ``P_mull(hit) = 1 - P_0(miss)^2``.
    """
    p_miss = hypergeom_zero(n_pop, n_succ, hand_size)
    return 1.0 - p_miss * p_miss


def _prob_a5_zero_and_u_total_zero(
    n_pop: int, k_a: int, k_u: int, hand_size: int, extra_draws: int
) -> float:
    """Exact P(A_5 == 0 and U_{5+d} == 0) for disjoint sets A, U."""
    if n_pop <= 0:
        return 1.0
    h = min(hand_size, n_pop)
    d = min(max(0, extra_draws), n_pop - h)
    # First h cards avoid A U U
    if n_pop - k_a - k_u < h:
        return 0.0
    p1 = math.comb(n_pop - k_a - k_u, h) / math.comb(n_pop, h)
    if d == 0:
        return p1
    # Next d cards from remaining (n_pop - h) cards avoid U (all k_u still in deck)
    rem_pop = n_pop - h
    if rem_pop - k_u < d:
        return 0.0
    p2 = math.comb(rem_pop - k_u, d) / math.comb(rem_pop, d)
    return p1 * p2


def prob_both_disjoint(n_pop: int, k_a: int, k_b: int, n_draw: int) -> float:
    """Exact P(A >= 1 and B >= 1 in n_draw) for disjoint A, B."""
    if k_a <= 0 or k_b <= 0 or n_pop <= 0 or n_draw < 2:
        return 0.0
    val = (
        1.0
        - hypergeom_zero(n_pop, k_a, n_draw)
        - hypergeom_zero(n_pop, k_b, n_draw)
        + hypergeom_zero(n_pop, k_a + k_b, n_draw)
    )
    return min(1.0, max(0.0, val))


def prob_both_disjoint_with_mulligan(
    n_pop: int,
    k_a: int,
    k_b: int,
    hand_size: int = 5,
    extra_draws: int = 1,
) -> float:
    """Exact P(A >= 1 and B >= 1 by hand_size + extra_draws) under A-keep mulligan.

    Keep policy: keep initial 5-card hand iff it contains >= 1 card from A;
    otherwise shuffle all 5 back into the deck and draw (5 + extra_draws) fresh.
    """
    if k_a <= 0 or k_b <= 0 or n_pop <= 0:
        return 0.0
    total_draw = min(n_pop, hand_size + max(0, extra_draws))
    if total_draw < 2:
        return 0.0
    p_a5_zero = hypergeom_zero(n_pop, k_a, hand_size)
    p_a5_hit = 1.0 - p_a5_zero
    p_b_total_zero = hypergeom_zero(n_pop, k_b, total_draw)
    p_a5_zero_b_total_zero = _prob_a5_zero_and_u_total_zero(
        n_pop, k_a, k_b, hand_size, extra_draws
    )
    # Keep branch: P(A_5 >= 1 and B_{5+d} >= 1)
    p_keep_success = p_a5_hit - p_b_total_zero + p_a5_zero_b_total_zero
    # Mulligan branch: initial 5 missed A -> fresh draw of total_draw cards
    p_mull_success = p_a5_zero * prob_both_disjoint(n_pop, k_a, k_b, total_draw)
    return min(1.0, max(0.0, p_keep_success + p_mull_success))


def prob_all3_disjoint(n_pop: int, k_a: int, k_b: int, k_c: int, n_draw: int) -> float:
    """Exact P(A >= 1 and B >= 1 and C >= 1 in n_draw) for pairwise disjoint A, B, C."""
    if k_a <= 0 or k_b <= 0 or k_c <= 0 or n_pop <= 0 or n_draw < 3:
        return 0.0
    val = (
        1.0
        - hypergeom_zero(n_pop, k_a, n_draw)
        - hypergeom_zero(n_pop, k_b, n_draw)
        - hypergeom_zero(n_pop, k_c, n_draw)
        + hypergeom_zero(n_pop, k_a + k_b, n_draw)
        + hypergeom_zero(n_pop, k_a + k_c, n_draw)
        + hypergeom_zero(n_pop, k_b + k_c, n_draw)
        - hypergeom_zero(n_pop, k_a + k_b + k_c, n_draw)
    )
    return min(1.0, max(0.0, val))


def prob_all3_disjoint_with_mulligan(
    n_pop: int,
    k_a: int,
    k_b: int,
    k_c: int,
    hand_size: int = 5,
    extra_draws: int = 3,
) -> float:
    """Exact P(A >= 1, B >= 1, C >= 1 by hand_size + extra_draws) under A-keep mulligan."""
    if k_a <= 0 or k_b <= 0 or k_c <= 0 or n_pop <= 0:
        return 0.0
    total_draw = min(n_pop, hand_size + max(0, extra_draws))
    if total_draw < 3:
        return 0.0
    p_a5_zero = hypergeom_zero(n_pop, k_a, hand_size)
    p_a5_hit = 1.0 - p_a5_zero

    # P(A_5 >= 1 and U_{total} == 0) = P(U_{total} == 0) - P(A_5 == 0 and U_{total} == 0)
    def _p_keep_and_zero(k_u: int) -> float:
        return hypergeom_zero(n_pop, k_u, total_draw) - _prob_a5_zero_and_u_total_zero(
            n_pop, k_a, k_u, hand_size, extra_draws
        )

    p_keep_success = (
        p_a5_hit
        - _p_keep_and_zero(k_b)
        - _p_keep_and_zero(k_c)
        + _p_keep_and_zero(k_b + k_c)
    )
    p_mull_success = p_a5_zero * prob_all3_disjoint(n_pop, k_a, k_b, k_c, total_draw)
    return min(1.0, max(0.0, p_keep_success + p_mull_success))


# ---------------------------------------------------------------------------
# Searcher clause parser
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class _SearcherClause:
    colors: Tuple[int, ...] = ()
    kinds: Tuple[int, ...] = ()
    levels: Tuple[int, ...] = ()
    traits: Tuple[str, ...] = ()
    names: Tuple[str, ...] = ()

    def matches(self, card: dict) -> bool:
        if self.kinds:
            kind = card.get("card_kind")
            # Dual cards (kind 5) can satisfy Digimon/Tamer/Option loosely if needed;
            # standard matching checks card_kind directly.
            if kind not in self.kinds:
                return False
        if self.colors:
            card_colors = set(card.get("card_colors") or ())
            if not (card_colors & set(self.colors)):
                return False
        if self.levels:
            lvl = card.get("level")
            if lvl not in self.levels:
                return False
        if self.traits:
            card_traits = {
                str(t).replace("\xa0", " ").strip().lower()
                for t in (card.get("type_eng") or ())
            }
            card_attrs = {
                str(a).replace("\xa0", " ").rstrip("}").strip().lower()
                for a in (card.get("attribute_eng") or ())
            }
            all_tags = card_traits | card_attrs
            if not any(
                tr in all_tags or any(tr in tag for tag in all_tags)
                for tr in self.traits
            ):
                return False
        if self.names:
            cname = str(card.get("card_name_eng") or "").replace("\xa0", " ").lower()
            if not any(nm in cname for nm in self.names):
                return False
        return True


@dataclass(frozen=True)
class _ParsedSearcher:
    reveal_k: int
    clauses: Tuple[_SearcherClause, ...]
    summary: str


def _parse_single_clause(text: str) -> Optional[_SearcherClause]:
    low = text.lower()
    colors: List[int] = []
    for cname, cidx in COLOR_NAME_TO_IDX.items():
        if re.search(rf"\b{cname}\b", low):
            colors.append(cidx)

    kinds: List[int] = []
    if re.search(r"\bdigimon\b", low):
        kinds.append(KIND_DIGIMON)
    if re.search(r"\btamer\b", low):
        kinds.append(KIND_TAMER)
    if re.search(r"\boption\b", low):
        kinds.append(KIND_OPTION)

    levels: List[int] = []
    m_range = _LEVEL_RANGE_RE.search(low)
    if m_range:
        levels = [int(m_range.group(1)), int(m_range.group(2))]
    else:
        m_hi = _LEVEL_HIGHER_RE.search(low)
        m_lo = _LEVEL_LOWER_RE.search(low)
        if m_hi:
            levels = list(range(int(m_hi.group(1)), 8))
        elif m_lo:
            levels = list(range(2, int(m_lo.group(1)) + 1))
        else:
            m_ex = _LEVEL_EXACT_RE.search(low)
            if m_ex:
                levels = [int(m_ex.group(1))]

    traits: List[str] = []
    for m in _BRACKET_TRAIT_RE.finditer(text):
        traits.append(m.group(1).strip().lower())
        if m.group(2):
            traits.append(m.group(2).strip().lower())
    for m in _IN_TRAITS_RE.finditer(text):
        tr = m.group(1).strip().lower()
        if tr not in traits:
            traits.append(tr)

    names: List[str] = []
    for m in _IN_NAME_RE.finditer(text):
        nm = m.group(1).strip().lower()
        if nm not in names:
            names.append(nm)
    if not names and not traits:
        for m in _EXACT_NAME_RE.finditer(text):
            nm = m.group(1).strip().lower()
            if nm not in names:
                names.append(nm)

    if not (colors or kinds or levels or traits or names):
        return None

    return _SearcherClause(
        colors=tuple(sorted(set(colors))),
        kinds=tuple(sorted(set(kinds))),
        levels=tuple(sorted(set(levels))),
        traits=tuple(dict.fromkeys(traits)),
        names=tuple(dict.fromkeys(names)),
    )


def _parse_searcher(card: dict) -> Optional[_ParsedSearcher]:
    eff = str(card.get("effect_description_eng") or "").replace("\xa0", " ")
    eff = re.sub(r"\s+", " ", eff).strip()
    m = _REVEAL_TOP_RE.search(eff)
    if not m:
        return None
    reveal_k = int(m.group(1))
    after = eff[m.end() :].strip(" .:")
    stop_m = _STOP_CLAUSE_RE.search(after)
    target_window = after[: stop_m.start()].strip() if stop_m else after[:220]
    if not target_window:
        return None

    # Split 2-target searchers: "... and (up to) 1 ... among them"
    raw_parts = re.split(
        r"\band\s+(?:up to\s+)?\d+\s+(?=(?:card|digimon|tamer|option|level|\[|red|blue|yellow|green|black|purple|white))",
        target_window,
        maxsplit=1,
        flags=re.IGNORECASE,
    )
    clauses: List[_SearcherClause] = []
    for part in raw_parts:
        parsed = _parse_single_clause(part)
        if parsed is not None:
            clauses.append(parsed)
    if not clauses:
        return None
    return _ParsedSearcher(
        reveal_k=reveal_k,
        clauses=tuple(clauses),
        summary=target_window[:120],
    )


# ---------------------------------------------------------------------------
# Public dataclasses
# ---------------------------------------------------------------------------


@dataclass
class SearcherDetail:
    """Analytical hit/whiff breakdown for a single reveal-top-k searcher."""

    card_id: str
    copies: int
    reveal_k: int
    hits_in_deck: int
    whiff_rate: float
    double_hit_rate: Optional[float] = None
    clause_summary: str = ""

    def to_dict(self) -> dict:
        return asdict(self)


@dataclass
class CurveMetrics:
    """Exact 32-dim analytical deck-curve & hypergeometric consistency summary."""

    deck_size: int
    egg_count: int
    counts: Dict[str, int]
    mean_play_cost: float
    mean_evo_cost: float
    lv3_to_lv4_ratio: float
    lv4_to_lv5_ratio: float
    p_lv3_open: float
    p_lv3_mull: float
    p_egg_matched_lv3_mull: float
    p_t1_play_mull: float
    p_brick_mull: float
    p_top_heavy_open: float
    p_tamer_by_t2: float
    p_option_color_live: float
    p_lv3_and_legal_lv4_t2: float
    p_lv3_lv4_lv5_chain_t3: float
    p_lv6_by_t4: float
    evo_dead_end_rate: float
    searcher_count: int
    mean_searcher_hit_rate: float
    worst_searcher_whiff_rate: float
    mean_double_hit_rate: float
    security_bomb_density: float
    floodgate_and_removal_density: float
    searcher_details: List[SearcherDetail] = field(default_factory=list)

    def to_vector(self) -> np.ndarray:
        """Return fixed-size ``(32,)`` float32 feature vector matching Spec Section 5.2."""
        c = self.counts
        vec = np.array(
            [
                # 0..10: counts & ratios
                min(c.get("lv3", 0) / 20.0, 2.0),
                min(c.get("lv4", 0) / 16.0, 2.0),
                min(c.get("lv5", 0) / 12.0, 2.0),
                min(c.get("lv6", 0) / 10.0, 2.0),
                min(c.get("lv7", 0) / 6.0, 2.0),
                min(c.get("digimon", 0) / 50.0, 1.5),
                min(c.get("tamer", 0) / 12.0, 2.0),
                min(c.get("option", 0) / 12.0, 2.0),
                min(c.get("ace", 0) / 8.0, 2.0),
                min(self.egg_count / 5.0, 1.5),
                # 10..14: curve & cost stats
                min(self.mean_play_cost / 15.0, 2.0),
                min(self.mean_evo_cost / 6.0, 2.0),
                min(self.lv3_to_lv4_ratio / 3.0, 1.0),
                min(self.lv4_to_lv5_ratio / 3.0, 1.0),
                # 14..22: opening hand & 1-mulligan odds
                self.p_lv3_open,
                self.p_lv3_mull,
                self.p_egg_matched_lv3_mull,
                self.p_t1_play_mull,
                self.p_brick_mull,
                self.p_top_heavy_open,
                self.p_tamer_by_t2,
                self.p_option_color_live,
                # 22..26: color-matched evo chain reachability
                self.p_lv3_and_legal_lv4_t2,
                self.p_lv3_lv4_lv5_chain_t3,
                self.p_lv6_by_t4,
                self.evo_dead_end_rate,
                # 26..30: searcher hit & whiff consistency
                min(self.searcher_count / 12.0, 2.0),
                self.mean_searcher_hit_rate,
                self.worst_searcher_whiff_rate,
                self.mean_double_hit_rate,
                # 30..32: tech / defensive coverage
                self.security_bomb_density,
                self.floodgate_and_removal_density,
            ],
            dtype=np.float32,
        )
        assert vec.shape == (CURVE_DIM,)
        return vec

    def to_dict(self) -> dict:
        d = asdict(self)
        d["searcher_details"] = [s.to_dict() for s in self.searcher_details]
        return d


@dataclass
class CurveGuardrails:
    """Optional user-configured hard guardrails for swap filtering."""

    min_lv3_count: Optional[int] = None
    max_brick_mull: Optional[float] = None
    min_egg_matched_lv3_mull: Optional[float] = None
    min_lv3_lv4_t2: Optional[float] = None
    max_worst_searcher_whiff: Optional[float] = None


def check_curve_guardrails(
    metrics: CurveMetrics, guardrails: Optional[CurveGuardrails]
) -> Tuple[bool, List[str]]:
    """Return ``(passes, violation_messages)`` for *metrics* under *guardrails*."""
    if guardrails is None:
        return True, []
    violations: List[str] = []
    lv3 = metrics.counts.get("lv3", 0)
    if guardrails.min_lv3_count is not None and lv3 < guardrails.min_lv3_count:
        violations.append(f"lv3={lv3} < min_lv3_count={guardrails.min_lv3_count}")
    if guardrails.max_brick_mull is not None and metrics.p_brick_mull > guardrails.max_brick_mull:
        violations.append(
            f"p_brick_mull={metrics.p_brick_mull:.3f} > max_brick_mull={guardrails.max_brick_mull:.3f}"
        )
    if (
        guardrails.min_egg_matched_lv3_mull is not None
        and metrics.p_egg_matched_lv3_mull < guardrails.min_egg_matched_lv3_mull
    ):
        violations.append(
            f"p_egg_matched_lv3_mull={metrics.p_egg_matched_lv3_mull:.3f} < {guardrails.min_egg_matched_lv3_mull:.3f}"
        )
    if (
        guardrails.min_lv3_lv4_t2 is not None
        and metrics.p_lv3_and_legal_lv4_t2 < guardrails.min_lv3_lv4_t2
    ):
        violations.append(
            f"p_lv3_and_legal_lv4_t2={metrics.p_lv3_and_legal_lv4_t2:.3f} < {guardrails.min_lv3_lv4_t2:.3f}"
        )
    if (
        guardrails.max_worst_searcher_whiff is not None
        and metrics.searcher_count > 0
        and metrics.worst_searcher_whiff_rate > guardrails.max_worst_searcher_whiff
    ):
        violations.append(
            f"worst_searcher_whiff={metrics.worst_searcher_whiff_rate:.3f} > {guardrails.max_worst_searcher_whiff:.3f}"
        )
    return len(violations) == 0, violations


# ---------------------------------------------------------------------------
# Core computation
# ---------------------------------------------------------------------------


def split_deck_counts(
    deck_ids: Sequence[str],
    cards_db: Optional[Dict[str, dict]] = None,
) -> Tuple[Dict[str, int], Dict[str, int]]:
    """Split a flat card-ID list into ``(main_counts, egg_counts)``."""
    db = cards_db if cards_db is not None else load_cards_db()
    main_counts: Dict[str, int] = {}
    egg_counts: Dict[str, int] = {}
    for cid in deck_ids:
        entry = db.get(cid)
        if entry is not None and entry.get("card_kind") == KIND_DIGI_EGG:
            egg_counts[cid] = egg_counts.get(cid, 0) + 1
        else:
            main_counts[cid] = main_counts.get(cid, 0) + 1
    return main_counts, egg_counts


def _can_digivolve_onto(upper: dict, lower: dict) -> bool:
    """True if *upper* has an evo_cost matching *lower*'s level and colors."""
    lower_lvl = lower.get("level")
    if lower_lvl is None:
        return False
    lower_colors = set(lower.get("card_colors") or ())
    for ec in upper.get("evo_costs") or ():
        if ec.get("level") == lower_lvl and ec.get("card_color") in lower_colors:
            return True
    return False


def _can_evo_over_eggs(card: dict, egg_colors: Set[int]) -> bool:
    if not egg_colors:
        return True
    for ec in card.get("evo_costs") or ():
        if ec.get("level") == 2 and ec.get("card_color") in egg_colors:
            return True
    return False


def _is_turn1_play(card: dict) -> bool:
    """Lv.3 Digimon, cost <= 4 Tamer, or Training / Memory Boost Option."""
    kind = card.get("card_kind")
    lvl = card.get("level")
    cost = card.get("play_cost")
    eff = str(card.get("effect_description_eng") or "").lower()
    if kind == KIND_DIGIMON and lvl == 3:
        return True
    if kind == KIND_TAMER and cost is not None and cost <= 4:
        return True
    if kind == KIND_OPTION and cost is not None and cost <= 3:
        if "delay" in eff or "reveal the top" in eff or "training" in eff:
            return True
    return False


def _option_ignores_color(card: dict) -> bool:
    eff = str(card.get("effect_description_eng") or "").lower()
    return (
        "ignore color requirements" in eff
        or "without meeting its color requirements" in eff
        or "without meeting color requirements" in eff
    )


def compute_curve_metrics(
    main_counts: Mapping[str, int],
    egg_counts: Optional[Mapping[str, int]] = None,
    cards_db: Optional[Dict[str, dict]] = None,
) -> CurveMetrics:
    """Compute exact 32-dim analytical hypergeometric curve metrics for a deck."""
    db = cards_db if cards_db is not None else load_cards_db()
    egg_map = dict(egg_counts or {})
    main_map = {cid: int(ct) for cid, ct in main_counts.items() if int(ct) > 0}

    n_main = sum(main_map.values())
    n_egg = sum(int(ct) for ct in egg_map.values() if int(ct) > 0)

    egg_colors: Set[int] = set()
    for cid, ct in egg_map.items():
        if ct <= 0:
            continue
        entry = db.get(cid)
        if entry:
            egg_colors.update(entry.get("card_colors") or ())

    counts = {
        "lv3": 0,
        "lv4": 0,
        "lv5": 0,
        "lv6": 0,
        "lv7": 0,
        "digimon": 0,
        "tamer": 0,
        "option": 0,
        "ace": 0,
        "egg": n_egg,
    }

    lv3_ids: List[Tuple[str, int, dict]] = []
    lv4_ids: List[Tuple[str, int, dict]] = []
    lv5_ids: List[Tuple[str, int, dict]] = []
    lv6_plus_count = 0
    lv5_plus_count = 0
    egg_matched_lv3_count = 0
    t1_play_count = 0
    tamer_count = 0
    sec_bomb_count = 0
    floodgate_removal_count = 0

    play_cost_sum = 0.0
    play_cost_n = 0
    evo_cost_sum = 0.0
    evo_cost_n = 0

    # Color sources in main deck (Digimon + Tamers)
    color_source_counts: Counter[int] = Counter()
    option_entries: List[Tuple[str, int, dict]] = []

    for cid, ct in main_map.items():
        card = db.get(cid)
        if card is None:
            continue
        kind = card.get("card_kind")
        lvl = card.get("level")
        eff = str(card.get("effect_description_eng") or "")
        inh = str(card.get("inherited_effect_description_eng") or "")
        sec = str(card.get("security_effect_description_eng") or "")
        full_text = f"{eff}\n{inh}\n{sec}"

        if kind == KIND_DIGIMON:
            counts["digimon"] += ct
            if lvl == 3:
                counts["lv3"] += ct
                lv3_ids.append((cid, ct, card))
                if _can_evo_over_eggs(card, egg_colors):
                    egg_matched_lv3_count += ct
            elif lvl == 4:
                counts["lv4"] += ct
                lv4_ids.append((cid, ct, card))
            elif lvl == 5:
                counts["lv5"] += ct
                lv5_ids.append((cid, ct, card))
                lv5_plus_count += ct
            elif lvl == 6:
                counts["lv6"] += ct
                lv6_plus_count += ct
                lv5_plus_count += ct
            elif lvl is not None and lvl >= 7:
                counts["lv7"] += ct
                lv6_plus_count += ct
                lv5_plus_count += ct
        elif kind == KIND_TAMER:
            counts["tamer"] += ct
            tamer_count += ct
        elif kind == KIND_OPTION:
            counts["option"] += ct
            option_entries.append((cid, ct, card))

        if kind in (KIND_DIGIMON, KIND_TAMER, KIND_DUAL):
            for col in card.get("card_colors") or ():
                color_source_counts[int(col)] += ct

        if "overflow" in eff.lower() or "blast digivolve" in eff.lower():
            counts["ace"] += ct

        if _is_turn1_play(card):
            t1_play_count += ct

        if sec.strip():
            sec_bomb_count += ct

        if _FLOODGATE_OR_REMOVAL_RE.search(full_text):
            floodgate_removal_count += ct

        pc = card.get("play_cost")
        if pc is not None:
            play_cost_sum += float(pc) * ct
            play_cost_n += ct

        ecs = card.get("evo_costs") or ()
        if ecs:
            min_ec = min(float(e.get("memory_cost", 0) or 0) for e in ecs)
            evo_cost_sum += min_ec * ct
            evo_cost_n += ct

    mean_play_cost = play_cost_sum / play_cost_n if play_cost_n > 0 else 0.0
    mean_evo_cost = evo_cost_sum / evo_cost_n if evo_cost_n > 0 else 0.0
    lv3_to_lv4_ratio = counts["lv3"] / max(counts["lv4"], 1) if counts["lv3"] > 0 else 0.0
    lv4_to_lv5_ratio = counts["lv4"] / max(counts["lv5"], 1) if counts["lv4"] > 0 else 0.0

    # --- Opening hand & 1-mulligan odds ---
    p_lv3_open = hypergeom_at_least(n_main, counts["lv3"], 5, 1)
    p_lv3_mull = mulligan_hit(n_main, counts["lv3"], 5)
    p_egg_matched_lv3_mull = mulligan_hit(n_main, egg_matched_lv3_count, 5)
    p_t1_play_mull = mulligan_hit(n_main, t1_play_count, 5)
    p_brick_mull = max(0.0, 1.0 - p_t1_play_mull)
    p_top_heavy_open = hypergeom_at_least(n_main, lv5_plus_count, 5, 3)
    p_tamer_by_t2 = hypergeom_at_least(n_main, tamer_count, 7, 1)

    # --- Option color-source reliability ---
    if not option_entries or n_main <= 0:
        p_option_color_live = 1.0
    else:
        opt_num = 0.0
        opt_den = 0
        for _cid, ct, card in option_entries:
            opt_den += ct
            if _option_ignores_color(card):
                opt_num += 1.0 * ct
                continue
            opt_colors = [int(c) for c in (card.get("card_colors") or ()) if int(c) != 7]
            if not opt_colors:
                opt_num += 1.0 * ct
                continue
            # Each required color must be present in egg deck or drawn in opener
            per_color_probs: List[float] = []
            for col in opt_colors:
                if col in egg_colors:
                    per_color_probs.append(1.0)
                else:
                    per_color_probs.append(mulligan_hit(n_main, color_source_counts.get(col, 0), 5))
            opt_num += min(per_color_probs) * ct
        p_option_color_live = opt_num / opt_den if opt_den > 0 else 1.0

    # --- Color-matched digivolution chain reachability ---
    # Count Lv.3s with >=1 legal Lv.4 target, Lv.4s with >=1 legal Lv.3 host, etc.
    lv3_with_lv4_target = 0
    lv3_dead_ends = 0
    for _cid3, ct3, c3 in lv3_ids:
        legal_lv4_copies = sum(ct4 for _cid4, ct4, c4 in lv4_ids if _can_digivolve_onto(c4, c3))
        if legal_lv4_copies > 0:
            lv3_with_lv4_target += ct3
        if legal_lv4_copies < 4:
            lv3_dead_ends += ct3

    lv4_with_lv3_host = 0
    lv4_dead_ends = 0
    for _cid4, ct4, c4 in lv4_ids:
        legal_lv3_copies = sum(ct3 for _cid3, ct3, c3 in lv3_ids if _can_digivolve_onto(c4, c3))
        if legal_lv3_copies > 0:
            lv4_with_lv3_host += ct4
        legal_lv5_copies = sum(ct5 for _cid5, ct5, c5 in lv5_ids if _can_digivolve_onto(c5, c4))
        if legal_lv5_copies < 4:
            lv4_dead_ends += ct4

    lv5_with_lv4_host = 0
    for _cid5, ct5, c5 in lv5_ids:
        if any(_can_digivolve_onto(c5, c4) for _cid4, _ct4, c4 in lv4_ids):
            lv5_with_lv4_host += ct5

    p_lv3_and_legal_lv4_t2 = prob_both_disjoint_with_mulligan(
        n_main, lv3_with_lv4_target, lv4_with_lv3_host, hand_size=5, extra_draws=1
    )
    p_lv3_lv4_lv5_chain_t3 = prob_all3_disjoint_with_mulligan(
        n_main,
        lv3_with_lv4_target,
        lv4_with_lv3_host,
        lv5_with_lv4_host,
        hand_size=5,
        extra_draws=3,
    )
    p_lv6_by_t4 = hypergeom_at_least(n_main, lv6_plus_count, 9, 1)
    lv34_total = counts["lv3"] + counts["lv4"]
    evo_dead_end_rate = (lv3_dead_ends + lv4_dead_ends) / lv34_total if lv34_total > 0 else 0.0

    # --- Reveal-top-k searcher hit/whiff consistency ---
    searcher_details: List[SearcherDetail] = []
    searcher_count = 0
    weighted_hit_sum = 0.0
    worst_whiff = 0.0
    double_hit_weighted_sum = 0.0
    double_hit_weight = 0

    n_rem = max(0, n_main - 1)
    for cid, ct in sorted(main_map.items()):
        card = db.get(cid)
        if card is None:
            continue
        parsed = _parse_searcher(card)
        if parsed is None:
            continue
        searcher_count += ct
        k_rev = parsed.reveal_k

        # Evaluate each clause against remaining copies in main deck
        # (subtract 1 copy of *cid* itself since it is the searcher being played)
        clause_hits_by_card: List[Dict[str, int]] = []
        for clause in parsed.clauses:
            matched: Dict[str, int] = {}
            for other_cid, other_ct in main_map.items():
                avail = other_ct - (1 if other_cid == cid else 0)
                if avail <= 0:
                    continue
                other_card = db.get(other_cid)
                if other_card is not None and clause.matches(other_card):
                    matched[other_cid] = avail
            clause_hits_by_card.append(matched)

        union_hits = 0
        for other_cid in set().union(*[m.keys() for m in clause_hits_by_card]):
            union_hits += max(m.get(other_cid, 0) for m in clause_hits_by_card)

        whiff_rate = hypergeom_zero(n_rem, union_hits, k_rev) if n_rem > 0 else 1.0
        hit_rate = 1.0 - whiff_rate

        double_hit: Optional[float] = None
        if len(clause_hits_by_card) >= 2 and n_rem > 0 and k_rev >= 2:
            m1, m2 = clause_hits_by_card[0], clause_hits_by_card[1]
            all_keys = set(m1.keys()) | set(m2.keys())
            u1 = sum(m1[k] for k in all_keys if k in m1 and k not in m2)
            u2 = sum(m2[k] for k in all_keys if k in m2 and k not in m1)
            overlap = sum(min(m1[k], m2[k]) for k in all_keys if k in m1 and k in m2)
            p_fail_double = (
                hypergeom_zero(n_rem, u1 + overlap, k_rev)
                + hypergeom_zero(n_rem, u2 + overlap, k_rev)
                - hypergeom_zero(n_rem, u1 + u2 + overlap, k_rev)
            )
            # Disjoint failure event: exactly 1 from overlap and 0 from u1 U u2
            rem_non_target = n_rem - u1 - u2 - overlap
            if overlap >= 1 and rem_non_target >= k_rev - 1 and k_rev <= n_rem:
                p_single_overlap = (
                    math.comb(overlap, 1) * math.comb(rem_non_target, k_rev - 1)
                ) / math.comb(n_rem, k_rev)
                p_fail_double += p_single_overlap
            double_hit = min(1.0, max(0.0, 1.0 - p_fail_double))
            double_hit_weighted_sum += double_hit * ct
            double_hit_weight += ct

        weighted_hit_sum += hit_rate * ct
        worst_whiff = max(worst_whiff, whiff_rate)
        searcher_details.append(
            SearcherDetail(
                card_id=cid,
                copies=ct,
                reveal_k=k_rev,
                hits_in_deck=union_hits,
                whiff_rate=whiff_rate,
                double_hit_rate=double_hit,
                clause_summary=parsed.summary,
            )
        )

    mean_searcher_hit_rate = (
        weighted_hit_sum / searcher_count if searcher_count > 0 else 1.0
    )
    mean_double_hit_rate = (
        double_hit_weighted_sum / double_hit_weight if double_hit_weight > 0 else 0.0
    )

    security_bomb_density = sec_bomb_count / n_main if n_main > 0 else 0.0
    floodgate_and_removal_density = (
        floodgate_removal_count / n_main if n_main > 0 else 0.0
    )

    return CurveMetrics(
        deck_size=n_main,
        egg_count=n_egg,
        counts=counts,
        mean_play_cost=mean_play_cost,
        mean_evo_cost=mean_evo_cost,
        lv3_to_lv4_ratio=lv3_to_lv4_ratio,
        lv4_to_lv5_ratio=lv4_to_lv5_ratio,
        p_lv3_open=p_lv3_open,
        p_lv3_mull=p_lv3_mull,
        p_egg_matched_lv3_mull=p_egg_matched_lv3_mull,
        p_t1_play_mull=p_t1_play_mull,
        p_brick_mull=p_brick_mull,
        p_top_heavy_open=p_top_heavy_open,
        p_tamer_by_t2=p_tamer_by_t2,
        p_option_color_live=p_option_color_live,
        p_lv3_and_legal_lv4_t2=p_lv3_and_legal_lv4_t2,
        p_lv3_lv4_lv5_chain_t3=p_lv3_lv4_lv5_chain_t3,
        p_lv6_by_t4=p_lv6_by_t4,
        evo_dead_end_rate=evo_dead_end_rate,
        searcher_count=searcher_count,
        mean_searcher_hit_rate=mean_searcher_hit_rate,
        worst_searcher_whiff_rate=worst_whiff if searcher_count > 0 else 0.0,
        mean_double_hit_rate=mean_double_hit_rate,
        security_bomb_density=security_bomb_density,
        floodgate_and_removal_density=floodgate_and_removal_density,
        searcher_details=searcher_details,
    )


def compute_curve_metrics_for_deck(
    deck_ids: Sequence[str],
    cards_db: Optional[Dict[str, dict]] = None,
) -> CurveMetrics:
    """Convenience wrapper accepting a flat deck list (main + eggs)."""
    db = cards_db if cards_db is not None else load_cards_db()
    main_counts, egg_counts = split_deck_counts(deck_ids, cards_db=db)
    return compute_curve_metrics(main_counts, egg_counts, cards_db=db)


def compute_swap_delta_curve(
    main_counts: Mapping[str, int],
    egg_counts: Optional[Mapping[str, int]],
    remove_id: str,
    add_id: str,
    *,
    baseline_metrics: Optional[CurveMetrics] = None,
    cards_db: Optional[Dict[str, dict]] = None,
) -> Tuple[CurveMetrics, np.ndarray]:
    """Compute post-swap ``CurveMetrics`` and exact ``(32,)`` ``delta_curve`` vector."""
    db = cards_db if cards_db is not None else load_cards_db()
    before = (
        baseline_metrics
        if baseline_metrics is not None
        else compute_curve_metrics(main_counts, egg_counts, cards_db=db)
    )
    after_counts = dict(main_counts)
    after_counts[remove_id] = after_counts.get(remove_id, 0) - 1
    if after_counts[remove_id] <= 0:
        after_counts.pop(remove_id, None)
    after_counts[add_id] = after_counts.get(add_id, 0) + 1

    after = compute_curve_metrics(after_counts, egg_counts, cards_db=db)
    delta = after.to_vector() - before.to_vector()
    return after, delta
