"""Unit tests for the shared CUDA-Graph GPU batching eval server."""
from __future__ import annotations

import socket
import struct
import threading
import time
from pathlib import Path

import pytest

from tools.gpu_eval_server import (
    OP_HANDSHAKE,
    STATUS_UNSUPPORTED,
    GpuBatchServer,
    _resolve_zip_path,
)


def test_resolve_zip_path_checks_sibling_and_extra_dirs(tmp_path: Path) -> None:
    models_dir = tmp_path / "models"
    league_dir = tmp_path / "live_league"
    extra_dir = tmp_path / "extra"
    models_dir.mkdir()
    league_dir.mkdir()
    extra_dir.mkdir()

    # Sibling .zip next to .onnx
    m1_zip = models_dir / "v34_gen1.zip"
    m1_zip.write_bytes(b"zip")
    assert _resolve_zip_path(str(models_dir / "v34_gen1.onnx"), []) == m1_zip.resolve()

    # Parent ../models/<stem>.zip from live_league/
    assert _resolve_zip_path(str(league_dir / "v34_gen1.onnx"), []) == m1_zip.resolve()

    # Extra search dir
    m2_zip = extra_dir / "v34_gen18.zip"
    m2_zip.write_bytes(b"zip")
    assert _resolve_zip_path(str(league_dir / "v34_gen18.onnx"), [extra_dir]) == m2_zip.resolve()

    # Missing .zip returns None
    assert _resolve_zip_path(str(league_dir / "legacy_v2.onnx"), [extra_dir]) is None


def test_handshake_returns_unsupported_for_missing_zip(tmp_path: Path) -> None:
    # Pick an ephemeral free port
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]

    srv = GpuBatchServer(
        host="127.0.0.1",
        port=port,
        dtype="fp32",
        buckets=(8,),
        target_batch=8,
        batch_wait_ms=0.0,
        model_dirs=[],
        preload=[],
        stats_interval=0.0,
    )
    t = threading.Thread(target=srv.start, daemon=True)
    t.start()
    try:
        # Wait until listening
        conn = None
        for _ in range(40):
            try:
                conn = socket.create_connection(("127.0.0.1", port), timeout=1.0)
                break
            except OSError:
                time.sleep(0.05)
        assert conn is not None, "server did not bind in time"
        with conn:
            missing_onnx = str(tmp_path / "missing_legacy.onnx").encode("utf-8")
            req = struct.pack("<BII", OP_HANDSHAKE, 5890, len(missing_onnx)) + missing_onnx
            conn.sendall(req)
            resp = conn.recv(14)
            assert len(resp) == 14
            status, slot_id, h, act, term = struct.unpack("<BIIIB", resp)
            assert status == STATUS_UNSUPPORTED
            assert slot_id == 0 and h == 0 and act == 0 and term == 0
    finally:
        srv.stop()
        t.join(timeout=3.0)
