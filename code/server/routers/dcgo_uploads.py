"""Ingestion endpoint for automatic uploads from the DcgoRecorder MelonLoader mod.

Accepts gzipped or plain NDJSON raw game recordings (`POST /dcgo/recordings/upload`),
validates token authentication + size limits + JSONL structure, deduplicates by SHA-256
of the uncompressed JSONL, and persists privately to DigitalOcean Spaces (with a local
directory fallback when `DCGO_RECORDINGS_DIR` is configured).
"""
from __future__ import annotations

import asyncio
import gzip
import hashlib
import hmac
import json
import logging
import os
import re
import uuid
import zlib
from pathlib import Path
from typing import Optional

from botocore.exceptions import ClientError
from fastapi import APIRouter, Header, HTTPException, Request
from pydantic import BaseModel

from server.config import settings
from server.limiter import limiter
from server.storage import spaces

logger = logging.getLogger(__name__)

router = APIRouter(tags=["dcgo-recordings"])

MAX_COMPRESSED_BYTES = 5 * 1024 * 1024     # 5 MB over the wire
MAX_DECOMPRESSED_BYTES = 25 * 1024 * 1024  # 25 MB uncompressed JSONL (zip-bomb guard)
MIN_VALID_ROWS = 3

_UPLOADER_RE = re.compile(r"[^A-Za-z0-9_-]+")


class DcgoUploadResponse(BaseModel):
    status: str  # "stored" | "duplicate"
    sha256: str
    key: str
    rows: int
    compressed_bytes: int
    uncompressed_bytes: int
    uploader: str
    has_end_game: bool


def _parse_configured_tokens() -> list[tuple[Optional[str], str]]:
    """Parse DCGO_UPLOAD_TOKEN / DCGO_UPLOAD_TOKENS.

    Supports either a bare token (`secret`) or comma-separated `token` / `label:token`
    pairs (`james:tok1,friend:tok2`) so individual tester tokens can be labeled & revoked.
    """
    raw = os.environ.get("DCGO_UPLOAD_TOKENS") or os.environ.get("DCGO_UPLOAD_TOKEN") or settings.dcgo_upload_tokens_raw
    if not raw:
        return []
    entries: list[tuple[Optional[str], str]] = []
    for part in raw.split(","):
        item = part.strip()
        if not item:
            continue
        if ":" in item:
            label, tok = item.split(":", 1)
            tok = tok.strip()
            label = _sanitize_uploader(label) or None
            if tok:
                entries.append((label, tok))
        else:
            entries.append((None, item))
    return entries


def _authenticate_token(provided: Optional[str]) -> Optional[str]:
    """Validate X-Upload-Token in constant time. Returns optional token-bound label."""
    configured = _parse_configured_tokens()
    if not configured:
        raise HTTPException(status_code=503, detail="DCGO upload ingestion is not configured on this server.")
    if not provided:
        raise HTTPException(status_code=401, detail="Missing X-Upload-Token header.")

    matched_label: Optional[str] = None
    matched = False
    for label, expected in configured:
        if hmac.compare_digest(provided.strip(), expected):
            matched = True
            matched_label = label
    if not matched:
        raise HTTPException(status_code=401, detail="Invalid X-Upload-Token.")
    return matched_label


def _sanitize_uploader(raw: Optional[str]) -> str:
    if not raw:
        return ""
    cleaned = _UPLOADER_RE.sub("", raw.strip())[:32]
    return cleaned


def _decompress_bounded(data: bytes, is_gzip: bool) -> bytes:
    if not is_gzip:
        if len(data) > MAX_DECOMPRESSED_BYTES:
            raise HTTPException(status_code=413, detail="Payload exceeds maximum size.")
        return data

    decomp = zlib.decompressobj(16 + zlib.MAX_WBITS)
    chunks: list[bytes] = []
    total = 0
    try:
        mv = memoryview(data)
        pos = 0
        step = 65536
        while pos < len(mv):
            piece = decomp.decompress(mv[pos : pos + step], MAX_DECOMPRESSED_BYTES - total + 1)
            total += len(piece)
            if total > MAX_DECOMPRESSED_BYTES:
                raise HTTPException(status_code=413, detail="Decompressed payload exceeds 25 MB limit.")
            if piece:
                chunks.append(piece)
            pos += step
        tail = decomp.flush(MAX_DECOMPRESSED_BYTES - total + 1)
        total += len(tail)
        if total > MAX_DECOMPRESSED_BYTES:
            raise HTTPException(status_code=413, detail="Decompressed payload exceeds 25 MB limit.")
        if tail:
            chunks.append(tail)
        if not decomp.eof:
            raise HTTPException(status_code=400, detail="Truncated gzip stream.")
        if decomp.unused_data:
            raise HTTPException(status_code=400, detail="Trailing data or multi-member gzip streams are not allowed.")
    except HTTPException:
        raise
    except zlib.error as exc:
        raise HTTPException(status_code=400, detail=f"Invalid gzip stream: {exc}") from exc

    return b"".join(chunks)


def _validate_raw_jsonl(raw_bytes: bytes) -> tuple[int, bool]:
    """Validate that raw_bytes is UTF-8 JSONL produced by DcgoRecorder."""
    try:
        text = raw_bytes.decode("utf-8")
    except UnicodeDecodeError as exc:
        raise HTTPException(status_code=400, detail="Payload must be valid UTF-8 JSONL.") from exc

    rows = 0
    has_dcgo_marker = False
    has_end_game = False
    for line in text.splitlines():
        s = line.strip()
        if not s:
            continue
        try:
            obj = json.loads(s)
        except json.JSONDecodeError as exc:
            raise HTTPException(status_code=400, detail=f"Malformed JSONL at row {rows + 1}: {exc.msg}") from exc
        if not isinstance(obj, dict):
            raise HTTPException(status_code=400, detail=f"JSONL row {rows + 1} must be a JSON object.")
        rows += 1
        method = str(obj.get("method") or "")
        if method.startswith("Snapshot.") or method.startswith("TurnStateMachine.") or method.startswith("PlayCardClass."):
            has_dcgo_marker = True
        if method in ("TurnStateMachine.EndGame", "Snapshot.EndGame"):
            has_end_game = True

    if rows < MIN_VALID_ROWS or not has_dcgo_marker:
        raise HTTPException(
            status_code=400,
            detail="Payload does not look like a DCGO recorder JSONL log.",
        )
    return rows, has_end_game


def _spaces_configured() -> bool:
    return bool(
        (os.environ.get("SPACES_ENDPOINT") or settings.spaces_endpoint_url)
        and (os.environ.get("SPACES_BUCKET") or settings.spaces_bucket)
        and (os.environ.get("SPACES_REGION") or getattr(settings, "spaces_region", None))
        and (os.environ.get("SPACES_KEY") or settings.spaces_access_key)
        and (os.environ.get("SPACES_SECRET") or settings.spaces_secret_key)
    )


def _local_dir() -> Optional[Path]:
    raw = os.environ.get("DCGO_RECORDINGS_DIR") or settings.dcgo_recordings_dir
    return Path(raw) if raw else None


def _store_recording(key: str, gz_bytes: bytes) -> str:
    """Persist gz_bytes idempotently. Returns 'stored' or 'duplicate'."""
    if _spaces_configured():
        try:
            spaces.head_object(key)
            return "duplicate"
        except ClientError as exc:
            code = str(exc.response.get("Error", {}).get("Code", ""))
            if code not in ("404", "NoSuchKey", "NotFound"):
                raise
        spaces.put_object(
            key=key,
            body=gz_bytes,
            content_type="application/gzip",
            acl="private",
        )
        return "stored"

    local_root = _local_dir()
    if local_root is not None:
        dest = local_root / key
        if dest.exists():
            return "duplicate"
        dest.parent.mkdir(parents=True, exist_ok=True)
        tmp = dest.parent / f".{dest.name}.{uuid.uuid4().hex}.tmp"
        try:
            tmp.write_bytes(gz_bytes)
            try:
                os.link(tmp, dest)
            except FileExistsError:
                return "duplicate"
        finally:
            tmp.unlink(missing_ok=True)
        return "stored"

    raise HTTPException(
        status_code=503,
        detail="No recording storage backend configured (set SPACES_* or DCGO_RECORDINGS_DIR).",
    )


@router.post("/dcgo/recordings/upload", response_model=DcgoUploadResponse)
@limiter.limit("30/minute")
async def upload_dcgo_recording(
    request: Request,
    x_upload_token: Optional[str] = Header(default=None, alias="X-Upload-Token"),
    x_uploader_id: Optional[str] = Header(default=None, alias="X-Uploader-Id"),
    x_recorder_version: Optional[str] = Header(default=None, alias="X-Recorder-Version"),
    content_encoding: Optional[str] = Header(default=None, alias="Content-Encoding"),
):
    """Receive one completed raw DCGO game recording from DcgoRecorder."""
    token_label = _authenticate_token(x_upload_token)

    # Stream request body with hard wire-size limit
    chunks: list[bytes] = []
    wire_size = 0
    async for chunk in request.stream():
        wire_size += len(chunk)
        if wire_size > MAX_COMPRESSED_BYTES:
            raise HTTPException(status_code=413, detail="Upload exceeds 5 MB limit.")
        chunks.append(chunk)
    body = b"".join(chunks)
    if not body:
        raise HTTPException(status_code=400, detail="Empty upload body.")

    is_gzip = (
        (content_encoding is not None and "gzip" in content_encoding.lower())
        or (len(body) >= 2 and body[0] == 0x1F and body[1] == 0x8B)
    )
    raw_bytes = _decompress_bounded(body, is_gzip=is_gzip)
    rows, has_end_game = _validate_raw_jsonl(raw_bytes)

    sha256 = hashlib.sha256(raw_bytes).hexdigest()
    gz_bytes = body if is_gzip else gzip.compress(raw_bytes, compresslevel=6)

    uploader = token_label or _sanitize_uploader(x_uploader_id) or "anon"
    # Content-addressed key (no UTC date prefix) so retries across midnight deduplicate cleanly.
    key = f"dcgo-recordings/raw/{uploader}/{sha256}.jsonl.gz"

    status = await asyncio.to_thread(_store_recording, key, gz_bytes)
    logger.info(
        "dcgo_recording_upload status=%s uploader=%s version=%s rows=%d gz_bytes=%d sha256=%s",
        status,
        uploader,
        x_recorder_version or "unknown",
        rows,
        len(gz_bytes),
        sha256[:12],
    )

    return DcgoUploadResponse(
        status=status,
        sha256=sha256,
        key=key,
        rows=rows,
        compressed_bytes=len(gz_bytes),
        uncompressed_bytes=len(raw_bytes),
        uploader=uploader,
        has_end_game=has_end_game,
    )
