"""Sync automatically uploaded DCGO raw JSONL games from DigitalOcean Spaces.

Usage:
    python code/dcgo-melon-recorder/download_uploads.py --out D:\dcgo-recordings-private\community
    python code/dcgo-melon-recorder/download_uploads.py --out ./community_raw --decompress

Requires SPACES_ENDPOINT, SPACES_REGION, SPACES_BUCKET, SPACES_KEY, SPACES_SECRET
(automatically loaded from .env if present).
"""
from __future__ import annotations

import argparse
import gzip
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from server.env import load_project_env  # noqa: E402
from server.storage import spaces  # noqa: E402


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
                dest_raw = dest_gz.with_suffix("")  # strip .gz -> .jsonl
                if not dest_raw.exists():
                    raw = gzip.decompress(dest_gz.read_bytes())
                    dest_raw.write_bytes(raw)

    print(f"Spaces sync complete: total={total}, downloaded={downloaded}, skipped={skipped} -> {out_root}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
