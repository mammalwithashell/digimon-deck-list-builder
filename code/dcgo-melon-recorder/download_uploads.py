r"""Sync automatically uploaded DCGO raw JSONL games from DigitalOcean Spaces.

Usage:
    python code/dcgo-melon-recorder/download_uploads.py --out D:\dcgo-recordings-private\community
    python code/dcgo-melon-recorder/download_uploads.py --out ./community_raw --decompress

Requires SPACES_ENDPOINT, SPACES_REGION, SPACES_BUCKET, SPACES_KEY, SPACES_SECRET
(automatically loaded from .env if present).
"""
from __future__ import annotations

import argparse
import os
import re
import sys
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from server.env import load_project_env  # noqa: E402
from server.storage import spaces  # noqa: E402

MAX_DECOMPRESSED_BYTES = 25 * 1024 * 1024
_SAFE_PART_RE = re.compile(r"[^A-Za-z0-9_-]+")


def _decompress_single_member_bounded(data: bytes) -> bytes:
    decomp = zlib.decompressobj(16 + zlib.MAX_WBITS)
    chunks: list[bytes] = []
    total = 0
    mv = memoryview(data)
    for pos in range(0, len(mv), 65536):
        piece = decomp.decompress(mv[pos : pos + 65536], MAX_DECOMPRESSED_BYTES - total + 1)
        total += len(piece)
        if total > MAX_DECOMPRESSED_BYTES:
            raise ValueError(f"Decompressed recording exceeds {MAX_DECOMPRESSED_BYTES} bytes")
        if piece:
            chunks.append(piece)
    tail = decomp.flush(MAX_DECOMPRESSED_BYTES - total + 1)
    total += len(tail)
    if total > MAX_DECOMPRESSED_BYTES:
        raise ValueError(f"Decompressed recording exceeds {MAX_DECOMPRESSED_BYTES} bytes")
    if tail:
        chunks.append(tail)
    if not decomp.eof or decomp.unused_data:
        raise ValueError("Invalid, truncated, or multi-member gzip stream")
    return b"".join(chunks)


def main() -> int:
    load_project_env()
    ap = argparse.ArgumentParser(description="Download uploaded DCGO recordings from DigitalOcean Spaces.")
    ap.add_argument("--prefix", default="dcgo-recordings/raw/", help="Spaces key prefix to sync.")
    ap.add_argument("--out", required=True, help="Local destination directory.")
    ap.add_argument("--decompress", action="store_true", help="Also write uncompressed .jsonl beside .jsonl.gz.")
    args = ap.parse_args()

    out_root = Path(args.out)
    out_root.mkdir(parents=True, exist_ok=True)

    client = spaces._client()
    bucket = spaces._bucket()
    paginator = client.get_paginator("list_objects_v2")

    total = 0
    downloaded = 0
    skipped = 0
    for page in paginator.paginate(Bucket=bucket, Prefix=args.prefix):
        for obj in page.get("Contents", []):
            key: str = obj["Key"]
            if not key.endswith(".jsonl.gz"):
                continue
            total += 1
            rel = key[len(args.prefix) :] if key.startswith(args.prefix) else key
            dest_gz = out_root / rel
            if dest_gz.exists() and dest_gz.stat().st_size == obj["Size"]:
                skipped += 1
            else:
                dest_gz.parent.mkdir(parents=True, exist_ok=True)
                data = client.get_object(Bucket=bucket, Key=key)["Body"].read()
                tmp = dest_gz.with_suffix(dest_gz.suffix + ".tmp")
                tmp.write_bytes(data)
                tmp.replace(dest_gz)
                downloaded += 1

            if args.decompress:
                # Emit top-level raw-*.jsonl filenames so triage_recordings.py discovers them directly.
                rel_parts = [p for p in Path(rel).parts if p not in ("", ".", "..")]
                stem = Path(rel_parts[-1]).with_suffix("").stem  # strip .jsonl.gz -> <sha256>
                prefix_tag = _SAFE_PART_RE.sub("_", "-".join(rel_parts[:-1])) if len(rel_parts) > 1 else "community"
                dest_raw = out_root / f"raw-{prefix_tag}-{stem}.jsonl"
                if not dest_raw.exists():
                    raw = _decompress_single_member_bounded(dest_gz.read_bytes())
                    tmp_raw = dest_raw.with_suffix(".jsonl.tmp")
                    tmp_raw.write_bytes(raw)
                    tmp_raw.replace(dest_raw)

    print(f"Spaces sync complete: total={total}, downloaded={downloaded}, skipped={skipped} -> {out_root}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
