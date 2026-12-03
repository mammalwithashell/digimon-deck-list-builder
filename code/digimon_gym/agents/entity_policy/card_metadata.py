"""Deterministic static card-metadata feature table baked into EntityAttention models.

Builds a `(vocab_size, CARD_STATIC_DIM)` float32 tensor indexed by the engine's
`CardRegistry` integer index (`0` reserved as all-zero padding). Because this
table is stored as a PyTorch buffer (`register_buffer`), it exports inside ONNX
graphs as a constant initializer so ONNX inference needs no external `cards.json`
while giving the policy zero-shot semantic features for newly swapped Architect
cards.
"""

from __future__ import annotations

import json
from functools import lru_cache
from pathlib import Path
from typing import Optional

import numpy as np

CARD_STATIC_DIM = 32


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


def _encode_card_entry(entry: dict) -> np.ndarray:
    vec = np.zeros(CARD_STATIC_DIM, dtype=np.float32)

    # 0..5: card_kind one-hot (0=Digimon, 1=Tamer, 2=Option, 3=DigiEgg, 4=Token, 5=Dual)
    kind = int(entry.get("card_kind", 0) or 0)
    if 0 <= kind < 6:
        vec[kind] = 1.0

    # 6..8: normalized level, play_cost, dp
    level = entry.get("level")
    vec[6] = min(float(level or 0) / 7.0, 1.5)
    play_cost = entry.get("play_cost")
    vec[7] = min(float(play_cost or 0) / 15.0, 2.0)
    dp = entry.get("dp")
    vec[8] = min(float(dp or 0) / 15000.0, 2.0)

    # 9..15: 7-color multi-hot (Red, Blue, Yellow, Green, Black, Purple, White)
    for c in entry.get("card_colors") or ():
        ci = int(c)
        if 0 <= ci < 7:
            vec[9 + ci] = 1.0

    # 16..18: digivolution cost summary + special/xros requirement flag
    evo_costs = entry.get("evo_costs") or ()
    if evo_costs:
        min_cost = min(int(e.get("memory_cost", 0) or 0) for e in evo_costs)
        min_lvl = min(int(e.get("level", 0) or 0) for e in evo_costs)
        vec[16] = min(float(min_cost) / 6.0, 2.0)
        vec[17] = min(float(min_lvl) / 7.0, 1.5)
    if str(entry.get("xros_req") or "").strip():
        vec[18] = 1.0

    # 19..31: printed mechanic & timing tags (case-insensitive substring scan)
    eff = str(entry.get("effect_description_eng") or "")
    inh = str(entry.get("inherited_effect_description_eng") or "")
    sec = str(entry.get("security_effect_description_eng") or "")
    full = f"{eff}\n{inh}\n{sec}".lower()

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


@lru_cache(maxsize=4)
def _cached_table(cards_json_str: str, vocab_size: int) -> bytes:
    table = np.zeros((vocab_size, CARD_STATIC_DIM), dtype=np.float32)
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
            table[idx] = _encode_card_entry(entry)
    return table.tobytes()


def build_card_static_table(
    vocab_size: int,
    cards_json_path: Optional[Path] = None,
) -> np.ndarray:
    """Return a `(vocab_size, CARD_STATIC_DIM)` float32 static card feature matrix."""
    path = Path(cards_json_path) if cards_json_path is not None else _default_cards_json_path()
    key = str(path.resolve()) if (path is not None and path.is_file()) else ""
    raw_bytes = _cached_table(key, int(vocab_size))
    return np.frombuffer(raw_bytes, dtype=np.float32).reshape(int(vocab_size), CARD_STATIC_DIM).copy()
