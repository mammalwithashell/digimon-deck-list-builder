"""Tests for POST /dcgo/recordings/upload ingestion endpoint."""
from __future__ import annotations

import gzip
import hashlib
import json
from pathlib import Path
from unittest.mock import MagicMock

import pytest
from botocore.exceptions import ClientError
from fastapi import FastAPI
from fastapi.testclient import TestClient

from server.limiter import limiter
from server.routers import dcgo_uploads


SAMPLE_GAME_LINES = [
    json.dumps({"seq": 1, "method": "TurnStateMachine.Init", "args": [], "tp": 0, "turn": 0}),
    json.dumps({"seq": 2, "method": "Snapshot.Init", "recorder": "0.3.0", "players": []}),
    json.dumps({"seq": 3, "method": "TurnStateMachine.SetRedraw", "args": [0, False], "tp": 0, "turn": 0}),
    json.dumps({"seq": 4, "method": "TurnStateMachine.EndGame", "args": ["Player:0", False, ""], "tp": 0, "turn": 5}),
    json.dumps({"seq": 5, "method": "Snapshot.EndGame", "recorder": "0.3.0", "players": []}),
]
SAMPLE_RAW = ("\n".join(SAMPLE_GAME_LINES) + "\n").encode("utf-8")
SAMPLE_GZ = gzip.compress(SAMPLE_RAW)


@pytest.fixture
def client(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> TestClient:
    app = FastAPI()
    app.state.limiter = limiter
    app.include_router(dcgo_uploads.router)

    # Clear Spaces env vars so tests default to local dir fallback unless overridden
    for k in ("SPACES_ENDPOINT", "SPACES_BUCKET", "SPACES_REGION", "SPACES_KEY", "SPACES_SECRET"):
        monkeypatch.delenv(k, raising=False)
    monkeypatch.setattr(dcgo_uploads.settings, "spaces_endpoint_url", None)
    monkeypatch.setattr(dcgo_uploads.settings, "spaces_bucket", None)
    if hasattr(dcgo_uploads.settings, "spaces_region"):
        monkeypatch.setattr(dcgo_uploads.settings, "spaces_region", None)
    monkeypatch.setattr(dcgo_uploads.settings, "spaces_access_key", None)
    monkeypatch.setattr(dcgo_uploads.settings, "spaces_secret_key", None)

    monkeypatch.setenv("DCGO_UPLOAD_TOKEN", "alice:tok-alice,tok-shared")
    monkeypatch.setenv("DCGO_RECORDINGS_DIR", str(tmp_path))
    monkeypatch.setattr(limiter, "enabled", False)
    return TestClient(app)


def test_gzip_upload_stores_and_deduplicates(client: TestClient, tmp_path: Path) -> None:
    headers = {
        "X-Upload-Token": "tok-shared",
        "X-Uploader-Id": "player_one!",
        "X-Recorder-Version": "0.3.0",
        "Content-Encoding": "gzip",
        "Content-Type": "application/x-ndjson",
    }
    r1 = client.post("/dcgo/recordings/upload", content=SAMPLE_GZ, headers=headers)
    assert r1.status_code == 200, r1.text
    body = r1.json()
    expected_sha = hashlib.sha256(SAMPLE_RAW).hexdigest()
    assert body["status"] == "stored"
    assert body["sha256"] == expected_sha
    assert body["rows"] == len(SAMPLE_GAME_LINES)
    assert body["uploader"] == "player_one"
    assert body["has_end_game"] is True
    stored_path = tmp_path / body["key"]
    assert stored_path.exists()
    assert gzip.decompress(stored_path.read_bytes()) == SAMPLE_RAW

    # Re-uploading identical payload deduplicates cleanly
    r2 = client.post("/dcgo/recordings/upload", content=SAMPLE_GZ, headers=headers)
    assert r2.status_code == 200
    assert r2.json()["status"] == "duplicate"
    assert r2.json()["sha256"] == expected_sha


def test_labeled_token_pins_uploader_label(client: TestClient) -> None:
    r = client.post(
        "/dcgo/recordings/upload",
        content=SAMPLE_RAW,
        headers={"X-Upload-Token": "tok-alice", "X-Uploader-Id": "spoofed"},
    )
    assert r.status_code == 200
    body = r.json()
    assert body["uploader"] == "alice"
    assert "/alice/" in body["key"]


def test_auth_missing_invalid_and_unconfigured(client: TestClient, monkeypatch: pytest.MonkeyPatch) -> None:
    assert client.post("/dcgo/recordings/upload", content=SAMPLE_GZ).status_code == 401
    assert (
        client.post("/dcgo/recordings/upload", content=SAMPLE_GZ, headers={"X-Upload-Token": "wrong"}).status_code
        == 401
    )

    monkeypatch.delenv("DCGO_UPLOAD_TOKEN", raising=False)
    monkeypatch.delenv("DCGO_UPLOAD_TOKENS", raising=False)
    monkeypatch.setattr(dcgo_uploads.settings, "dcgo_upload_tokens_raw", None)
    assert (
        client.post("/dcgo/recordings/upload", content=SAMPLE_GZ, headers={"X-Upload-Token": "tok-shared"}).status_code
        == 503
    )


def test_rejects_invalid_payloads_and_corrupt_gzip(client: TestClient) -> None:
    hdrs = {"X-Upload-Token": "tok-shared"}
    assert client.post("/dcgo/recordings/upload", content=b"", headers=hdrs).status_code == 400
    assert client.post("/dcgo/recordings/upload", content=b"not json\n", headers=hdrs).status_code == 400
    # Valid JSONL but not DCGO recorder rows
    junk = b'{"a":1}\n{"b":2}\n{"c":3}\n'
    assert client.post("/dcgo/recordings/upload", content=junk, headers=hdrs).status_code == 400
    # Corrupt gzip stream
    assert (
        client.post(
            "/dcgo/recordings/upload",
            content=b"\x1f\x8bnot-a-valid-gzip",
            headers={**hdrs, "Content-Encoding": "gzip"},
        ).status_code
        == 400
    )
    # Truncated gzip stream
    assert (
        client.post(
            "/dcgo/recordings/upload",
            content=SAMPLE_GZ[:-6],
            headers={**hdrs, "Content-Encoding": "gzip"},
        ).status_code
        == 400
    )
    # Concatenated multi-member gzip stream
    assert (
        client.post(
            "/dcgo/recordings/upload",
            content=SAMPLE_GZ + SAMPLE_GZ,
            headers={**hdrs, "Content-Encoding": "gzip"},
        ).status_code
        == 400
    )


def test_rejects_zip_bomb_and_oversized_upload(client: TestClient, monkeypatch: pytest.MonkeyPatch) -> None:
    hdrs = {"X-Upload-Token": "tok-shared", "Content-Encoding": "gzip"}
    monkeypatch.setattr(dcgo_uploads, "MAX_DECOMPRESSED_BYTES", 1024)
    big_raw = (SAMPLE_RAW * 50)  # >> 1024 bytes uncompressed, tiny gzipped
    big_gz = gzip.compress(big_raw)
    assert len(big_gz) < 1024
    r = client.post("/dcgo/recordings/upload", content=big_gz, headers=hdrs)
    assert r.status_code == 413

    monkeypatch.setattr(dcgo_uploads, "MAX_COMPRESSED_BYTES", 100)
    r2 = client.post("/dcgo/recordings/upload", content=SAMPLE_GZ, headers=hdrs)
    assert r2.status_code == 413


def test_spaces_backend_uploads_private_object(client: TestClient, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("SPACES_ENDPOINT", "https://nyc3.digitaloceanspaces.com")
    monkeypatch.setenv("SPACES_BUCKET", "test-bucket")
    monkeypatch.setenv("SPACES_REGION", "nyc3")
    monkeypatch.setenv("SPACES_KEY", "k")
    monkeypatch.setenv("SPACES_SECRET", "s")

    stored_objects: dict[str, bytes] = {}
    head_keys: list[str] = []

    def _fake_head(key: str) -> dict:
        head_keys.append(key)
        if key not in stored_objects:
            raise ClientError({"Error": {"Code": "404", "Message": "Not Found"}}, "HeadObject")
        return {"ContentLength": len(stored_objects[key])}

    def _fake_put(*, key: str, body: bytes, content_type: str, acl: str) -> None:
        stored_objects[key] = body

    head_mock = MagicMock(side_effect=_fake_head)
    put_mock = MagicMock(side_effect=_fake_put)
    monkeypatch.setattr(dcgo_uploads.spaces, "head_object", head_mock)
    monkeypatch.setattr(dcgo_uploads.spaces, "put_object", put_mock)

    hdrs = {"X-Upload-Token": "tok-alice", "Content-Encoding": "gzip"}
    r1 = client.post("/dcgo/recordings/upload", content=SAMPLE_GZ, headers=hdrs)
    assert r1.status_code == 200
    assert r1.json()["status"] == "stored"
    put_mock.assert_called_once()
    kwargs = put_mock.call_args.kwargs
    assert kwargs["acl"] == "private"
    assert kwargs["content_type"] == "application/gzip"
    assert kwargs["body"] == SAMPLE_GZ

    # Second call hits head_object with the exact same key -> duplicate, no second put_object
    r2 = client.post("/dcgo/recordings/upload", content=SAMPLE_GZ, headers=hdrs)
    assert r2.status_code == 200
    assert r2.json()["status"] == "duplicate"
    assert r2.json()["key"] == r1.json()["key"]
    assert head_keys == [r1.json()["key"], r1.json()["key"]]
    assert put_mock.call_count == 1


def test_missing_spaces_region_falls_back_to_local(
    client: TestClient, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("SPACES_ENDPOINT", "https://nyc3.digitaloceanspaces.com")
    monkeypatch.setenv("SPACES_BUCKET", "test-bucket")
    monkeypatch.setenv("SPACES_KEY", "k")
    monkeypatch.setenv("SPACES_SECRET", "s")
    monkeypatch.delenv("SPACES_REGION", raising=False)

    r = client.post(
        "/dcgo/recordings/upload",
        content=SAMPLE_GZ,
        headers={"X-Upload-Token": "tok-alice", "Content-Encoding": "gzip"},
    )
    assert r.status_code == 200
    assert r.json()["status"] == "stored"
    assert (tmp_path / r.json()["key"]).exists()
