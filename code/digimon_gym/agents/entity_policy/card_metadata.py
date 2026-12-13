"""Deterministic static card-metadata feature table baked into EntityAttention models.

Builds a `(vocab_size, dim)` float32 tensor indexed by the engine's `CardRegistry`
integer index (`0` reserved as all-zero padding). Because this table is stored as
a PyTorch buffer (`register_buffer`), it exports inside ONNX graphs as a constant
initializer so ONNX inference needs no external `cards.json` while giving the
policy zero-shot semantic features for newly swapped Architect cards.

Versions:
- `feature_version = 1` (`CARD_STATIC_DIM_V1 = 32`, default for `standard_v3` &
  legacy checkpoints): core stats, colors, evo/xros summary, and 13 coarse tags.
- `feature_version = 2` (`CARD_STATIC_DIM_V2 = 128`, default for `standard_v4`):
  adds granular timing & tactical effect-clause features (separating `[On Play]`,
  `[When Digivolving]`, `[When Attacking]`, `[All Turns]`, `[Inherited]`,
  security-trash / sec-to-hand, evo-by-effect, tamer-tuck/trash, cost-reduction,
  DP-minus, bounce, etc.), 48 curated meta/archetype traits, and 13 hashed-trait
  buckets covering all 367+ traits for Architect zero-shot generalization.
"""

from __future__ import annotations

import hashlib
import json
from functools import lru_cache
from pathlib import Path
from typing import Optional

import numpy as np

CARD_STATIC_DIM_V1 = 32
CARD_STATIC_DIM_V2 = 128
# Backward-compatible alias used by legacy callers/tests expecting v1 dim.
CARD_STATIC_DIM = CARD_STATIC_DIM_V1

# 48 high-impact meta & archetype traits (exact case-insensitive match against `type_eng`).
CURATED_META_TRAITS: tuple[str, ...] = (
    "ts",
    "iliad",
    "olympos xii",
    "royal knight",
    "data squad",
    "virus busters",
    "three musketeers",
    "liberator",
    "x antibody",
    "cs",
    "puppet",
    "holy warrior",
    "holy beast",
    "dragonkin",
    "reptile",
    "dinosaur",
    "cyborg",
    "machine",
    "beast",
    "beastkin",
    "insectoid",
    "wizard",
    "mutant",
    "vegetation",
    "fairy",
    "shaman",
    "mammal",
    "adventure",
    "hero",
    "demon lord",
    "seven great demon lords",
    "titan",
    "avian",
    "dark dragon",
    "angel",
    "fallen angel",
    "composite",
    "xros heart",
    "blue flare",
    "glowing dawn",
    "alysion",
    "beatbreak",
    "hybrid",
    "dark animal",
    "undead",
    "aquatic",
    "unidentified",
    "shambala",
)
_CURATED_TRAIT_INDEX: dict[str, int] = {t: i for i, t in enumerate(CURATED_META_TRAITS)}
_TRAIT_HASH_BUCKETS = 13


def card_static_dim_for_version(feature_version: int) -> int:
    if int(feature_version) == 1:
        return CARD_STATIC_DIM_V1
    if int(feature_version) == 2:
        return CARD_STATIC_DIM_V2
    raise ValueError(f"Unsupported card static feature_version={feature_version!r} (expected 1 or 2)")


def _default_cards_json_path() -> Optional[Path]:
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
    return None


def _encode_core_prefix(entry: dict, vec: np.ndarray) -> tuple[str, str, str, str]:
    """Write indices 0..19 (kind, stats, colors, evo/xros) and return lowercased text tuple."""
    kind = int(entry.get("card_kind", 0) or 0)
    if 0 <= kind < 6:
        vec[kind] = 1.0

    level = entry.get("level")
    vec[6] = min(float(level or 0) / 7.0, 1.5)
    play_cost = entry.get("play_cost")
    vec[7] = min(float(play_cost or 0) / 15.0, 2.0)
    dp = entry.get("dp")
    vec[8] = min(float(dp or 0) / 15000.0, 2.0)

    for c in entry.get("card_colors") or ():
        ci = int(c)
        if 0 <= ci < 7:
            vec[9 + ci] = 1.0

    evo_costs = entry.get("evo_costs") or ()
    if evo_costs:
        min_cost = min(int(e.get("memory_cost", 0) or 0) for e in evo_costs)
        min_lvl = min(int(e.get("level", 0) or 0) for e in evo_costs)
        vec[16] = min(float(min_cost) / 6.0, 2.0)
        vec[17] = min(float(min_lvl) / 7.0, 1.5)
    if str(entry.get("xros_req") or "").strip():
        vec[18] = 1.0

    eff = str(entry.get("effect_description_eng") or "").lower()
    inh = str(entry.get("inherited_effect_description_eng") or "").lower()
    sec = str(entry.get("security_effect_description_eng") or "").lower()
    full = f"{eff}\n{inh}\n{sec}"
    return eff, inh, sec, full


def _encode_card_entry_v1(entry: dict) -> np.ndarray:
    vec = np.zeros(CARD_STATIC_DIM_V1, dtype=np.float32)
    _eff, _inh, sec, full = _encode_core_prefix(entry, vec)

    vec[19] = 1.0 if "blocker" in full else 0.0
    vec[20] = 1.0 if ("rush" in full or "blitz" in full) else 0.0
    vec[21] = 1.0 if ("jamming" in full or "piercing" in full) else 0.0
    vec[22] = 1.0 if ("reboot" in full or "evade" in full or "armor purge" in full) else 0.0
    vec[23] = 1.0 if "delay" in full else 0.0
    vec[24] = 1.0 if "training" in full else 0.0
    vec[25] = 1.0 if ("dna digivolution" in full or "digixros" in full or "link" in full) else 0.0
    vec[26] = 1.0 if ("overflow" in full or "blast digivolve" in full or "counter" in full) else 0.0
    vec[27] = 1.0 if bool(sec.strip()) else 0.0
    vec[28] = 1.0 if ("[on play]" in full or "[when digivolving]" in full) else 0.0
    vec[29] = 1.0 if ("delete" in full or "return" in full or "de-digivolve" in full) else 0.0
    vec[30] = 1.0 if ("draw " in full or "reveal the top" in full) else 0.0
    vec[31] = 1.0 if ("gain " in full and "memory" in full) or ("reduce" in full and "cost" in full) else 0.0
    return vec


def _encode_card_entry_v2(entry: dict) -> np.ndarray:
    vec = np.zeros(CARD_STATIC_DIM_V2, dtype=np.float32)
    eff, inh, sec, full = _encode_core_prefix(entry, vec)

    # 19..33: Granular timing & zone scopes (14 floats)
    vec[19] = 1.0 if "[on play]" in eff else 0.0
    vec[20] = 1.0 if "[when digivolving]" in eff else 0.0
    vec[21] = 1.0 if "[when attacking]" in eff else 0.0
    vec[22] = 1.0 if "[when attacking]" in inh else 0.0
    vec[23] = 1.0 if "[all turns]" in full else 0.0
    vec[24] = 1.0 if "[your turn]" in full else 0.0
    vec[25] = 1.0 if "[opponent's turn]" in full else 0.0
    vec[26] = 1.0 if ("[end of your turn]" in full or "[end of all turns]" in full) else 0.0
    vec[27] = 1.0 if ("[start of your main phase]" in full or "[start of your turn]" in full) else 0.0
    vec[28] = 1.0 if "[main]" in eff else 0.0
    vec[29] = 1.0 if "[on deletion]" in full else 0.0
    vec[30] = 1.0 if bool(inh.strip()) else 0.0
    vec[31] = 1.0 if bool(sec.strip()) else 0.0
    vec[32] = 1.0 if "[trash]" in full else 0.0

    # 33..49: Combat & protection keywords (16 floats)
    vec[33] = 1.0 if "blocker" in full else 0.0
    vec[34] = 1.0 if "rush" in full else 0.0
    vec[35] = 1.0 if "blitz" in full else 0.0
    vec[36] = 1.0 if "jamming" in full else 0.0
    vec[37] = 1.0 if "piercing" in full else 0.0
    vec[38] = 1.0 if "reboot" in full else 0.0
    vec[39] = 1.0 if ("evade" in full or "armor purge" in full) else 0.0
    vec[40] = 1.0 if "alliance" in full else 0.0
    vec[41] = 1.0 if "raid" in full else 0.0
    vec[42] = 1.0 if "collision" in full else 0.0
    vec[43] = 1.0 if ("vortex" in full or "overclock" in full) else 0.0
    vec[44] = 1.0 if ("barrier" in full or "would leave the battle area" in full or "prevent" in full) else 0.0
    vec[45] = 1.0 if "delay" in full else 0.0
    vec[46] = 1.0 if "training" in full else 0.0
    vec[47] = 1.0 if ("blast digivolve" in full or "blast dna" in full or "overflow" in full) else 0.0
    vec[48] = 1.0 if ("dna digivolution" in full or "digixros" in full or "burst digivolve" in full or "link" in full) else 0.0

    # 49..67: Tactical effect-clause semantics (18 floats)
    vec[49] = 1.0 if ("trash your opponent's top security" in full or "trash the top card of your opponent's security" in full or "opponent's security" in full and "trash" in full) else 0.0
    vec[50] = 1.0 if ("add your top security" in full or "top card of your security" in full and "hand" in full) else 0.0
    vec[51] = 1.0 if "recovery +" in full else 0.0
    vec[52] = 1.0 if ("-1000 dp" in full or "-2000 dp" in full or "-3000 dp" in full or "-4000 dp" in full or "-5000 dp" in full or "-6000 dp" in full or "-7000 dp" in full or "-8000 dp" in full or "-9000 dp" in full or "-10000 dp" in full or "-12000 dp" in full or "-13000 dp" in full or "-15000 dp" in full or "dp for the turn" in full or "gets -" in full and "dp" in full) else 0.0
    vec[53] = 1.0 if "delete " in full else 0.0
    vec[54] = 1.0 if ("return " in full and "to the hand" in full) else 0.0
    vec[55] = 1.0 if ("return " in full and ("bottom of the deck" in full or "top of the deck" in full)) else 0.0
    vec[56] = 1.0 if "de-digivolve" in full else 0.0
    vec[57] = 1.0 if ("suspend " in full and "unsuspend" not in full.replace("suspend ", "")) or "suspend 1 of your opponent" in full else 0.0
    vec[58] = 1.0 if "unsuspend" in full else 0.0
    vec[59] = 1.0 if ("play " in full and "without paying the cost" in full) else 0.0
    vec[60] = 1.0 if ("may digivolve into" in full or "digivolve into" in full and "without paying the cost" in full or "cost reduced by" in full and "digivolve" in full) else 0.0
    vec[61] = 1.0 if ("reduce the " in full and "cost" in full) or ("cost reduced by" in full) else 0.0
    vec[62] = 1.0 if ("face down under" in full or "under this tamer" in full or "under one of your tamers" in full) else 0.0
    vec[63] = 1.0 if ("trash " in full and ("from under" in full or "digivolution card" in full)) else 0.0
    vec[64] = 1.0 if ("draw " in full or "reveal the top" in full) else 0.0
    vec[65] = 1.0 if ("gain " in full and "memory" in full) or ("set your memory to" in full) else 0.0
    vec[66] = 1.0 if ("isn't affected by" in full or "aren't affected by" in full or "can't activate" in full or "can't play" in full or "can't gain memory" in full) else 0.0

    # 67..115: 48 curated meta/archetype traits
    # 115..128: 13 deterministic hashed trait buckets covering all 367+ traits
    traits = entry.get("type_eng") or ()
    for raw_trait in traits:
        norm = str(raw_trait or "").strip().lower()
        if not norm:
            continue
        idx = _CURATED_TRAIT_INDEX.get(norm)
        if idx is not None:
            vec[67 + idx] = 1.0
        bucket = int.from_bytes(hashlib.blake2b(norm.encode("utf-8"), digest_size=2).digest(), "little") % _TRAIT_HASH_BUCKETS
        vec[115 + bucket] = 1.0

    return vec


def _encode_card_entry(entry: dict, feature_version: int = 1) -> np.ndarray:
    if int(feature_version) == 2:
        return _encode_card_entry_v2(entry)
    return _encode_card_entry_v1(entry)


@lru_cache(maxsize=8)
def _cached_table(cards_json_str: str, vocab_size: int, feature_version: int) -> bytes:
    dim = card_static_dim_for_version(feature_version)
    table = np.zeros((vocab_size, dim), dtype=np.float32)
    path = Path(cards_json_str) if cards_json_str else None
    if path is None or not path.is_file():
        return table.tobytes()

    raw = json.loads(path.read_text(encoding="utf-8"))
    entries = raw.values() if isinstance(raw, dict) else raw
    for entry in entries:
        if not isinstance(entry, dict):
            continue
        idx = int(entry.get("index", 0) or 0)
        if 1 <= idx < vocab_size:
            table[idx] = _encode_card_entry(entry, feature_version=feature_version)
    return table.tobytes()


def build_card_static_table(
    vocab_size: int,
    cards_json_path: Optional[Path] = None,
    *,
    feature_version: int = 1,
) -> np.ndarray:
    """Return a `(vocab_size, dim)` float32 static card feature matrix."""
    dim = card_static_dim_for_version(feature_version)
    path = Path(cards_json_path) if cards_json_path is not None else _default_cards_json_path()
    key = str(path.resolve()) if (path is not None and path.is_file()) else ""
    raw_bytes = _cached_table(key, int(vocab_size), int(feature_version))
    return np.frombuffer(raw_bytes, dtype=np.float32).reshape(int(vocab_size), dim).copy()
