"""Card & Meta-Tech Feature Encoders for Architect v2 (Spec Section 5.1).

Combines two complementary 48-dim card representations (``CARD_RAW_DIM = 96``):
  1. ``PilotBakedCardEmbed`` (48 floats, frozen by default): loaded from a
     ``standard_v3`` Pilot's ``SharedCardEncoder.bake_for_export()`` table
     (either from a ``.pt``/``.zip`` checkpoint or an exported ``.onnx``
     constant initializer), with a deterministic zero-shot fallback built from
     ``card_metadata.build_card_static_table`` when no v3 pilot is provided.
  2. ``ArchitectMetaTechFeatures`` (48 floats, deterministic from ``data/cards.json``):
     explicitly encodes split-zone keywords, granular removal taxonomy,
     floodgate/hate axes, engine/consistency hooks, attribute one-hot, and a
     10-dim signed feature-hash over ``type_eng`` tribal traits.

Pure Python + NumPy + PyTorch. No DB/auth imports.
"""

from __future__ import annotations

import hashlib
import logging
import re
from collections import Counter
from pathlib import Path
from typing import Dict, Mapping, Optional, Sequence, Tuple

import numpy as np
import torch

from digimon_gym.agents.architect_curve import load_cards_db
from digimon_gym.agents.entity_policy.card_metadata import (
    CARD_STATIC_DIM,
    build_card_static_table,
)

logger = logging.getLogger(__name__)

PILOT_BAKED_DIM = 48
CARD_META_TECH_DIM = 48
CARD_RAW_DIM = PILOT_BAKED_DIM + CARD_META_TECH_DIM  # 96

# ---------------------------------------------------------------------------
# Deterministic regexes for ArchitectMetaTechFeatures (48 dims)
# ---------------------------------------------------------------------------

_RE_DP_MINUS = re.compile(r"-\d{3,5}\s*dp", re.IGNORECASE)
_RE_LINGERING_DP = re.compile(
    r"(?:all of your opponent's digimon get -\d|for the turn[^.]{0,40}-\d{3,5}\s*dp|until the end of your opponent's turn[^.]{0,40}-\d{3,5}\s*dp)",
    re.IGNORECASE,
)
_RE_HARD_DELETE = re.compile(r"\bdelete\b", re.IGNORECASE)
_RE_BOUNCE_HAND = re.compile(r"return\b[^.]{0,45}\bto (?:the |its owner's )?hand", re.IGNORECASE)
_RE_BOTTOM_DECK = re.compile(r"(?:bottom|top) of (?:the |its owner's |their owners' )?deck", re.IGNORECASE)
_RE_DE_DIGIVOLVE = re.compile(r"de-digivolve", re.IGNORECASE)
_RE_SUSPEND_STUN = re.compile(
    r"(?:\bsuspend\b|can't unsuspend|cannot unsuspend|can't attack|cannot attack)",
    re.IGNORECASE,
)
_RE_SOURCE_STRIP = re.compile(
    r"trash\s+(?:the\s+)?(?:top|bottom|\d+|any)\b[^.]{0,35}digivolution cards?",
    re.IGNORECASE,
)
_RE_TAMER_REMOVAL = re.compile(
    r"(?:delete|return|place|trash)\b[^.]{0,40}opponent's\s+(?:digimon or )?tamer",
    re.IGNORECASE,
)
_RE_SEC_TRASH = re.compile(
    r"trash\b[^.]{0,35}(?:opponent's\s+)?security",
    re.IGNORECASE,
)

# Floodgate & hate axes
_RE_BLOCKS_PLAY_EFF = re.compile(
    r"(?:can't|cannot)\s+play\s+(?:digimon|cards?)\s+by\s+effects?",
    re.IGNORECASE,
)
_RE_BLOCKS_MEM_GAIN = re.compile(
    r"(?:can't|cannot)\s+gain\s+memory",
    re.IGNORECASE,
)
_RE_BLOCKS_COST_RED = re.compile(
    r"(?:can't|cannot)\s+reduce\s+(?:play|digivolution)\s+costs?",
    re.IGNORECASE,
)
_RE_BLOCKS_DIGIVOLVE = re.compile(
    r"(?:can't|cannot)\s+digivolve",
    re.IGNORECASE,
)
_RE_BLOCKS_ATK_BLK = re.compile(
    r"(?:can't|cannot)\s+(?:attack|block)",
    re.IGNORECASE,
)
_RE_IMMUNITY = re.compile(
    r"(?:isn't|aren't|not)\s+affected\s+by\s+(?:the\s+)?effects?",
    re.IGNORECASE,
)
_RE_PROTECTION = re.compile(
    r"(?:armor purge|evade|partition|decoy|barrier|would leave the battle area|prevent that deletion)",
    re.IGNORECASE,
)
_RE_PLAYS_BY_EFF = re.compile(
    r"play\s+(?:up to\s+)?\d+\b[^.]{0,45}(?:without paying|by (?:this|an) effect|from your (?:hand|trash|security|digivolution))",
    re.IGNORECASE,
)

# Engine & consistency hooks
_RE_SEARCHER = re.compile(r"reveal the top \d+ cards? of your deck", re.IGNORECASE)
_RE_DRAW_ENGINE = re.compile(r"<\s*draw\s+\d+\s*>|draw \d+ cards?", re.IGNORECASE)
_RE_MEM_SETTER = re.compile(r"if you have 2 or less memory,\s*set it to 3", re.IGNORECASE)
_RE_COST_REDUCER = re.compile(r"reduce the (?:play|digivolution) cost", re.IGNORECASE)
_RE_TRASH_REC_MILL = re.compile(
    r"(?:trash the top \d+ cards? of your deck|from your trash to your hand|play[^.]{0,30}from your trash)",
    re.IGNORECASE,
)
_RE_SEC_RECOVERY = re.compile(r"recovery\s*\+\d", re.IGNORECASE)

_ATTRIBUTES = ("vaccine", "virus", "data", "free", "variable")


def _norm_text(raw: Optional[str]) -> str:
    return str(raw or "").replace("\xa0", " ").strip()


def encode_architect_meta_tech(entry: Mapping[str, object]) -> np.ndarray:
    """Compute the deterministic 48-float ``ArchitectMetaTechFeatures`` vector for one card."""
    vec = np.zeros(CARD_META_TECH_DIM, dtype=np.float32)

    eff = _norm_text(entry.get("effect_description_eng"))  # type: ignore[arg-type]
    inh = _norm_text(entry.get("inherited_effect_description_eng"))  # type: ignore[arg-type]
    sec = _norm_text(entry.get("security_effect_description_eng"))  # type: ignore[arg-type]
    lnk = _norm_text(entry.get("link_effect_description_eng"))  # type: ignore[arg-type]
    eff_l, inh_l, sec_l = eff.lower(), inh.lower(), sec.lower()
    full = f"{eff}\n{inh}\n{sec}\n{lnk}"

    # 0..8: Split-zone presence & effect hooks
    vec[0] = 1.0 if eff else 0.0
    vec[1] = 1.0 if inh else 0.0
    vec[2] = 1.0 if sec else 0.0
    vec[3] = 1.0 if lnk else 0.0
    vec[4] = 1.0 if ("blocker" in eff_l) else 0.0
    vec[5] = 1.0 if ("blocker" in inh_l) else 0.0
    vec[6] = 1.0 if any(k in eff_l for k in ("rush", "blitz", "jamming", "piercing")) else 0.0
    vec[7] = 1.0 if any(k in inh_l for k in ("rush", "blitz", "jamming", "piercing")) or bool(
        sec_l and ("activate this card's" in sec_l or "play this card" in sec_l or "delete" in sec_l)
    ) else 0.0

    # 8..18: Granular removal taxonomy (10)
    vec[8] = 1.0 if _RE_DP_MINUS.search(full) else 0.0
    vec[9] = 1.0 if _RE_LINGERING_DP.search(full) else 0.0
    vec[10] = 1.0 if _RE_HARD_DELETE.search(full) else 0.0
    vec[11] = 1.0 if _RE_BOUNCE_HAND.search(full) else 0.0
    vec[12] = 1.0 if _RE_BOTTOM_DECK.search(full) else 0.0
    vec[13] = 1.0 if _RE_DE_DIGIVOLVE.search(full) else 0.0
    vec[14] = 1.0 if _RE_SUSPEND_STUN.search(full) else 0.0
    vec[15] = 1.0 if _RE_SOURCE_STRIP.search(full) else 0.0
    vec[16] = 1.0 if _RE_TAMER_REMOVAL.search(full) else 0.0
    vec[17] = 1.0 if _RE_SEC_TRASH.search(full) else 0.0

    # 18..26: Floodgate & hate axes (8)
    vec[18] = 1.0 if _RE_BLOCKS_PLAY_EFF.search(full) else 0.0
    vec[19] = 1.0 if _RE_BLOCKS_MEM_GAIN.search(full) else 0.0
    vec[20] = 1.0 if _RE_BLOCKS_COST_RED.search(full) else 0.0
    vec[21] = 1.0 if _RE_BLOCKS_DIGIVOLVE.search(full) else 0.0
    vec[22] = 1.0 if _RE_BLOCKS_ATK_BLK.search(full) else 0.0
    vec[23] = 1.0 if _RE_IMMUNITY.search(full) else 0.0
    vec[24] = 1.0 if _RE_PROTECTION.search(full) else 0.0
    vec[25] = 1.0 if _RE_PLAYS_BY_EFF.search(full) else 0.0

    # 26..32: Engine & consistency hooks (6)
    vec[26] = 1.0 if _RE_SEARCHER.search(full) else 0.0
    vec[27] = 1.0 if _RE_DRAW_ENGINE.search(full) else 0.0
    vec[28] = 1.0 if _RE_MEM_SETTER.search(full) else 0.0
    vec[29] = 1.0 if _RE_COST_REDUCER.search(full) else 0.0
    vec[30] = 1.0 if _RE_TRASH_REC_MILL.search(full) else 0.0
    vec[31] = 1.0 if _RE_SEC_RECOVERY.search(full) else 0.0

    # 32..38: Attribute one-hot (6)
    attrs = entry.get("attribute_eng") or ()
    attr_str = ""
    if isinstance(attrs, (list, tuple)) and attrs:
        attr_str = str(attrs[0]).strip().lower()
    elif isinstance(attrs, str):
        attr_str = attrs.strip().lower()
    if attr_str in _ATTRIBUTES:
        vec[32 + _ATTRIBUTES.index(attr_str)] = 1.0
    else:
        vec[37] = 1.0

    # 38..48: Signed feature-hash tribal trait signature (10)
    traits = entry.get("type_eng") or ()
    if isinstance(traits, str):
        traits = [traits]
    if traits:
        hvec = np.zeros(10, dtype=np.float32)
        for tr in traits:
            t_clean = _norm_text(str(tr)).lower()
            if not t_clean:
                continue
            digest = hashlib.blake2b(t_clean.encode("utf-8"), digest_size=8).digest()
            bucket = digest[0] % 10
            sign = 1.0 if (digest[1] & 1) == 0 else -1.0
            hvec[bucket] += sign
        norm = float(np.linalg.norm(hvec))
        if norm > 1e-6:
            vec[38:48] = hvec / norm

    return vec


# ---------------------------------------------------------------------------
# Baked Pilot SharedCardEncoder loader & unified CardFeatureBank
# ---------------------------------------------------------------------------


def _sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 16), b""):
            h.update(chunk)
    return h.hexdigest()


def _extract_baked_table_from_onnx(onnx_path: Path) -> Optional[np.ndarray]:
    """Extract the baked ``(vocab_size, 48)`` ``SharedCardEncoder`` table from a v3 ONNX graph."""
    try:
        import onnx
        from onnx import numpy_helper

        model = onnx.load(str(onnx_path))
        best: Optional[np.ndarray] = None
        for init in model.graph.initializer:
            dims = list(init.dims)
            if len(dims) == 2 and dims[1] == PILOT_BAKED_DIM and dims[0] >= 256:
                arr = numpy_helper.to_array(init).astype(np.float32, copy=True)
                if "_export_baked_table" in init.name or "card_encoder" in init.name:
                    return arr
                if best is None or arr.shape[0] > best.shape[0]:
                    best = arr
        return best
    except Exception:
        logger.debug("Could not extract baked table from ONNX %s", onnx_path, exc_info=True)
        return None


def _extract_baked_table_from_torch(ckpt_path: Path) -> Optional[np.ndarray]:
    """Extract baked ``(vocab_size, 48)`` table from a PyTorch ``.pt`` or SB3 ``.zip`` checkpoint."""
    try:
        state_dict: Optional[Mapping[str, torch.Tensor]] = None
        if ckpt_path.suffix == ".zip":
            import io
            import zipfile

            with zipfile.ZipFile(ckpt_path, "r") as zf:
                if "policy.pth" in zf.namelist():
                    state_dict = torch.load(
                        io.BytesIO(zf.read("policy.pth")), map_location="cpu", weights_only=False
                    )
        else:
            raw = torch.load(ckpt_path, map_location="cpu", weights_only=False)
            if isinstance(raw, Mapping):
                state_dict = raw.get("policy_state_dict") or raw.get("state_dict") or raw

        if not isinstance(state_dict, Mapping):
            return None

        # Find card_encoder prefix (e.g. "features_extractor.trunk.card_encoder.")
        static_key = next((k for k in state_dict if k.endswith("card_encoder.card_static_table")), None)
        if static_key is None:
            # Check for already-baked table
            baked_key = next((k for k in state_dict if k.endswith("_export_baked_table")), None)
            if baked_key is not None:
                return state_dict[baked_key].detach().cpu().numpy().astype(np.float32, copy=True)
            return None

        prefix = static_key[: -len("card_static_table")]
        static_t = state_dict[f"{prefix}card_static_table"].float()
        id_w = state_dict[f"{prefix}id_embedding.weight"].float()
        w0 = state_dict[f"{prefix}proj.0.weight"].float()
        b0 = state_dict[f"{prefix}proj.0.bias"].float()
        ln_w = state_dict[f"{prefix}proj.1.weight"].float()
        ln_b = state_dict[f"{prefix}proj.1.bias"].float()

        with torch.no_grad():
            x = torch.cat([static_t, id_w], dim=-1)
            x = torch.nn.functional.linear(x, w0, b0)
            x = torch.nn.functional.layer_norm(x, (x.shape[-1],), ln_w, ln_b)
            x = torch.nn.functional.gelu(x)
            return x.cpu().numpy().astype(np.float32, copy=True)
    except Exception:
        logger.debug("Could not extract baked table from torch ckpt %s", ckpt_path, exc_info=True)
        return None


def _build_zero_shot_pilot_table(vocab_size: int, cards_json_path: Optional[Path] = None) -> np.ndarray:
    """Deterministic 48-dim zero-shot fallback when no v3 Pilot checkpoint is supplied.

    Places the 32-dim ``card_static_table`` in dims ``0..32`` and a deterministic
    orthogonal-ish hash projection of card index in dims ``32..48`` (scaled down
    so static features dominate zero-shot).
    """
    static = build_card_static_table(vocab_size, cards_json_path=cards_json_path)
    out = np.zeros((vocab_size, PILOT_BAKED_DIM), dtype=np.float32)
    out[:, :CARD_STATIC_DIM] = static
    # Deterministic small residual identity features for indices 1..vocab_size-1
    rng = np.random.default_rng(20261128)
    proj = rng.normal(0.0, 0.15, size=(CARD_STATIC_DIM, PILOT_BAKED_DIM - CARD_STATIC_DIM)).astype(
        np.float32
    )
    out[1:, CARD_STATIC_DIM:] = np.tanh(static[1:] @ proj)
    return out


class CardFeatureBank:
    """Unified 96-dim card feature lookup table for Architect v2 models.

    Maps string ``card_id`` (e.g. ``"BT21-008"``) -> ``(96,)`` float32 vector
    ``[PilotBakedCardEmbed(48), ArchitectMetaTechFeatures(48)]``.
    """

    def __init__(
        self,
        *,
        pilot_model_path: Optional[str | Path] = None,
        cards_db: Optional[Dict[str, dict]] = None,
        cards_json_path: Optional[Path] = None,
        baked_pilot_table: Optional[np.ndarray] = None,
    ):
        self.cards_db: Dict[str, dict] = (
            cards_db if cards_db is not None else load_cards_db(cards_json_path)
        )

        # Build card_id -> CardRegistry integer index mapping
        self.card_id_to_idx: Dict[str, int] = {}
        max_idx = 0
        for cid, entry in self.cards_db.items():
            idx = int(entry.get("index", 0) or 0)
            if idx > 0:
                self.card_id_to_idx[cid] = idx
                if idx > max_idx:
                    max_idx = idx
        self.vocab_size = max(max_idx + 1, 256)

        self.pilot_model_path: Optional[str] = str(pilot_model_path) if pilot_model_path else None
        self.pilot_model_sha256: str = "zero_shot_fallback"
        self.loaded_from_pilot: bool = False

        if baked_pilot_table is not None:
            pilot_tbl = np.asarray(baked_pilot_table, dtype=np.float32)
            self.loaded_from_pilot = True
            self.pilot_model_sha256 = "explicit_table"
        else:
            pilot_tbl = None
            if pilot_model_path is not None:
                p = Path(pilot_model_path)
                if p.is_file():
                    if p.suffix == ".onnx":
                        pilot_tbl = _extract_baked_table_from_onnx(p)
                    elif p.suffix in (".pt", ".pth", ".zip"):
                        pilot_tbl = _extract_baked_table_from_torch(p)
                    if pilot_tbl is not None:
                        self.loaded_from_pilot = True
                        self.pilot_model_sha256 = _sha256_file(p)
            if pilot_tbl is None:
                pilot_tbl = _build_zero_shot_pilot_table(self.vocab_size, cards_json_path)

        # Resize/pad pilot table to match vocab_size if needed
        if pilot_tbl.shape[0] < self.vocab_size:
            padded = np.zeros((self.vocab_size, PILOT_BAKED_DIM), dtype=np.float32)
            padded[: pilot_tbl.shape[0]] = pilot_tbl[:, :PILOT_BAKED_DIM]
            pilot_tbl = padded
        else:
            self.vocab_size = pilot_tbl.shape[0]
            pilot_tbl = pilot_tbl[:, :PILOT_BAKED_DIM]

        self.pilot_table: np.ndarray = np.ascontiguousarray(pilot_tbl, dtype=np.float32)
        self.card_encoder_hash: str = _sha256_bytes(self.pilot_table.tobytes())

        # Deterministic 48-dim ArchitectMetaTechFeatures table
        meta_tbl = np.zeros((self.vocab_size, CARD_META_TECH_DIM), dtype=np.float32)
        for cid, entry in self.cards_db.items():
            idx = self.card_id_to_idx.get(cid, 0)
            if 1 <= idx < self.vocab_size:
                meta_tbl[idx] = encode_architect_meta_tech(entry)
        self.meta_tech_table: np.ndarray = np.ascontiguousarray(meta_tbl, dtype=np.float32)

        # Combined (vocab_size, 96) table
        self.combined_table: np.ndarray = np.ascontiguousarray(
            np.concatenate([self.pilot_table, self.meta_tech_table], axis=-1),
            dtype=np.float32,
        )
        # Cache fallback vectors for synthetic/unindexed card IDs (tests or brand-new cards)
        self._fallback_cache: Dict[str, np.ndarray] = {}

    def get_card_index(self, card_id: str) -> int:
        return self.card_id_to_idx.get(card_id, 0)

    def get_pilot_embed(self, card_id: str) -> np.ndarray:
        """Return frozen 48-dim ``PilotBakedCardEmbed`` for *card_id*."""
        idx = self.card_id_to_idx.get(card_id, 0)
        if 1 <= idx < self.vocab_size:
            return self.pilot_table[idx]
        return self._fallback_vector(card_id)[:PILOT_BAKED_DIM]

    def get_card_vector(self, card_id: str) -> np.ndarray:
        """Return 96-dim ``[PilotBaked(48), MetaTech(48)]`` vector for *card_id*."""
        idx = self.card_id_to_idx.get(card_id, 0)
        if 1 <= idx < self.vocab_size:
            return self.combined_table[idx]
        return self._fallback_vector(card_id)

    def _fallback_vector(self, card_id: str) -> np.ndarray:
        cached = self._fallback_cache.get(card_id)
        if cached is not None:
            return cached
        vec = np.zeros(CARD_RAW_DIM, dtype=np.float32)
        entry = self.cards_db.get(card_id)
        if entry is not None:
            vec[PILOT_BAKED_DIM:] = encode_architect_meta_tech(entry)
        else:
            # Deterministic hash signature so unknown/synthetic IDs remain distinct
            digest = hashlib.blake2b(card_id.encode("utf-8"), digest_size=16).digest()
            arr = np.frombuffer(digest, dtype=np.uint8).astype(np.float32) / 255.0 - 0.5
            vec[:16] = arr
        self._fallback_cache[card_id] = vec
        return vec

    def encode_card_list(self, card_ids: Sequence[str]) -> np.ndarray:
        """Return ``(len(card_ids), 96)`` float32 matrix."""
        if not card_ids:
            return np.zeros((0, CARD_RAW_DIM), dtype=np.float32)
        return np.stack([self.get_card_vector(cid) for cid in card_ids], axis=0)

    def encode_pilot_embeds(self, card_ids: Sequence[str]) -> np.ndarray:
        """Return ``(len(card_ids), 48)`` float32 matrix of frozen pilot card embeds."""
        if not card_ids:
            return np.zeros((0, PILOT_BAKED_DIM), dtype=np.float32)
        return np.stack([self.get_pilot_embed(cid) for cid in card_ids], axis=0)

    def encode_deck_tokens(
        self,
        deck_ids: Sequence[str],
        *,
        max_unique: int = 32,
    ) -> Tuple[np.ndarray, np.ndarray]:
        """Encode a deck into unique card tokens ``(max_unique, 97)`` and mask ``(max_unique,)``.

        Each token is ``[card_vec(96), copy_count / 4.0]``. Ordering is sorted by
        ``(-count, card_id)`` for deterministic padding truncation.
        """
        counts = Counter(deck_ids)
        items = sorted(counts.items(), key=lambda kv: (-kv[1], kv[0]))[:max_unique]
        tokens = np.zeros((max_unique, CARD_RAW_DIM + 1), dtype=np.float32)
        mask = np.zeros((max_unique,), dtype=np.float32)
        for i, (cid, ct) in enumerate(items):
            tokens[i, :CARD_RAW_DIM] = self.get_card_vector(cid)
            tokens[i, CARD_RAW_DIM] = min(float(ct) / 4.0, 1.5)
            mask[i] = 1.0
        return tokens, mask

    def pool_deck_mean_max(self, deck_ids: Sequence[str]) -> np.ndarray:
        """Return copy-weighted ``[mean(96), max(96)]`` = ``(192,)`` deck embedding."""
        counts = Counter(deck_ids)
        if not counts:
            return np.zeros(CARD_RAW_DIM * 2, dtype=np.float32)
        vecs = np.stack([self.get_card_vector(cid) for cid in counts], axis=0)
        weights = np.array([float(counts[cid]) for cid in counts], dtype=np.float32)
        w_sum = float(weights.sum()) or 1.0
        mean_v = (vecs * weights[:, None]).sum(axis=0) / w_sum
        max_v = vecs.max(axis=0)
        return np.concatenate([mean_v, max_v], axis=0).astype(np.float32)

    def pool_deck_pool_mean_max(
        self,
        deck_pool: Sequence[Tuple[Sequence[str], float]],
    ) -> np.ndarray:
        """Weighted average of ``pool_deck_mean_max`` across an opponent's local deck pool."""
        if not deck_pool:
            return np.zeros(CARD_RAW_DIM * 2, dtype=np.float32)
        acc = np.zeros(CARD_RAW_DIM * 2, dtype=np.float32)
        w_tot = 0.0
        for cards, w in deck_pool:
            if not cards or w <= 0:
                continue
            acc += float(w) * self.pool_deck_mean_max(cards)
            w_tot += float(w)
        if w_tot > 0:
            acc /= w_tot
        return acc

    def provenance(self) -> Dict[str, object]:
        return {
            "pilot_model_path": self.pilot_model_path,
            "pilot_model_sha256": self.pilot_model_sha256,
            "card_encoder_hash": self.card_encoder_hash,
            "loaded_from_pilot": self.loaded_from_pilot,
            "vocab_size": self.vocab_size,
        }
