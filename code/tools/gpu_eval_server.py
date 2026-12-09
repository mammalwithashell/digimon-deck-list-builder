"""Shared CUDA-Graph GPU batching inference server for Rust MCTS self-play.

Multiple `digimon-engine-cli` worker processes opt in via
`DIGIMON_EVAL_SERVER=127.0.0.1:PORT`. Each worker opens a persistent TCP
connection (`TCP_NODELAY`), sends a model handshake, and streams MCTS leaf
batches (`obs, h_in, c_in`). A single dedicated CUDA thread micro-batches
concurrent requests per model slot and executes pre-captured CUDA Graphs in
FP16/FP32/BF16, amortizing kernel launches across all workers.

Models without a resolvable `.zip` checkpoint (or non-Entity policies) receive
`STATUS_UNSUPPORTED`, allowing the Rust client to fall back transparently to
local CPU ONNX.

Usage:
    PYTHONPATH=code python -u code/tools/gpu_eval_server.py \\
        --host 127.0.0.1 --port 19740 --dtype fp16 \\
        --model-dirs path/to/models path/to/v34_models
"""

from __future__ import annotations

import argparse
import collections
import ctypes
import json
import os
import signal
import socket
import struct
import sys
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Dict, List, Optional, Sequence, Tuple

import numpy as np
import torch

CODE_ROOT = Path(__file__).resolve().parents[1]
if str(CODE_ROOT) not in sys.path:
    sys.path.insert(0, str(CODE_ROOT))

from digimon_gym.agents import value_activation as value_activation_mod
from digimon_gym.agents.maskable_recurrent import MaskableRecurrentPPO

OP_HANDSHAKE = 0
OP_EVAL = 1

STATUS_OK = 0
STATUS_UNSUPPORTED = 1
STATUS_ERROR = 2

DEFAULT_BUCKETS = (6, 12, 18, 24, 36, 48, 64, 96, 128, 192, 256)


def _recv_exact(sock: socket.socket, n: int) -> Optional[memoryview]:
    """Read exactly `n` bytes into a fresh bytearray; return None on clean EOF."""
    buf = bytearray(n)
    view = memoryview(buf)
    got = 0
    while got < n:
        r = sock.recv_into(view[got:])
        if r == 0:
            if got == 0:
                return None
            raise EOFError(f"unexpected EOF after {got}/{n} bytes")
        got += r
    return view


def _resolve_zip_path(requested_path: str, extra_dirs: Sequence[Path]) -> Optional[Path]:
    """Resolve a requested `.onnx` or `.zip` path to a loadable SB3 `.zip`."""
    p = Path(requested_path)
    # Strip Windows verbatim prefix `\\?\` if Rust `fs::canonicalize` added it.
    s = str(p)
    if s.startswith("\\\\?\\"):
        p = Path(s[4:])

    if p.suffix.lower() == ".zip" and p.is_file():
        return p.resolve()

    candidates: List[Path] = []
    if p.suffix.lower() == ".onnx":
        candidates.append(p.with_suffix(".zip"))
        # Common layout: live_league/<stem>.onnx -> ../models/<stem>.zip
        candidates.append(p.parent.parent / "models" / f"{p.stem}.zip")
    else:
        candidates.append(p.with_suffix(".zip"))

    stem_zip = f"{p.stem}.zip"
    for d in extra_dirs:
        candidates.append(d / stem_zip)

    for c in candidates:
        if c.is_file():
            return c.resolve()
    return None


def _check_terminal_value(model, requested_path: str) -> bool:
    if getattr(model, "digimon_value_semantics", None) == "terminal_outcome":
        return True
    s = requested_path[4:] if requested_path.startswith("\\\\?\\") else requested_path
    meta_path = Path(f"{s}.meta.json")
    if meta_path.is_file():
        try:
            meta = json.loads(meta_path.read_text(encoding="utf-8"))
            if meta.get("value_semantics") == "terminal_outcome":
                return True
        except Exception:
            pass
    return False


class _CombinedStepModule(torch.nn.Module):
    def __init__(self, policy, value_act: str, amp_dtype: Optional[torch.dtype]):
        super().__init__()
        self.policy = policy
        self.value_act = value_act
        self.amp_dtype = amp_dtype

    def forward(
        self, obs: torch.Tensor, h_in: torch.Tensor, c_in: torch.Tensor
    ) -> Tuple[torch.Tensor, torch.Tensor, torch.Tensor, torch.Tensor]:
        if self.amp_dtype is not None:
            with torch.autocast(device_type="cuda", dtype=self.amp_dtype):
                logits, value, h_out, c_out = self.policy.forward_single_step_onnx(obs, h_in, c_in)
                if self.value_act == "tanh":
                    value = torch.tanh(value)
        else:
            logits, value, h_out, c_out = self.policy.forward_single_step_onnx(obs, h_in, c_in)
            if self.value_act == "tanh":
                value = torch.tanh(value)
        return (
            logits.float().contiguous(),
            value.squeeze(-1).float().contiguous(),
            h_out.squeeze(0).float().contiguous(),
            c_out.squeeze(0).float().contiguous(),
        )


@dataclass
class _GraphBucket:
    batch_size: int
    graph: torch.cuda.CUDAGraph
    obs_in: torch.Tensor
    h_in: torch.Tensor
    c_in: torch.Tensor
    logits_out: torch.Tensor
    values_out: torch.Tensor
    h_out: torch.Tensor
    c_out: torch.Tensor


class CudaGraphSlot:
    """One loaded EntityAttentionRecurrentPolicy with pre-captured CUDA Graphs."""

    def __init__(
        self,
        slot_id: int,
        zip_path: Path,
        requested_path: str,
        dtype_name: str,
        buckets: Sequence[int],
        graph_pool: Optional[Tuple[int, int]] = None,
    ):
        self.slot_id = slot_id
        self.zip_path = zip_path
        self.dtype_name = dtype_name
        self._graph_pool = graph_pool
        self.amp_dtype: Optional[torch.dtype] = {
            "fp32": None,
            "fp16": torch.float16,
            "bf16": torch.bfloat16,
        }[dtype_name]

        model = MaskableRecurrentPPO.load(str(zip_path), device="cuda")
        policy = model.policy
        if not hasattr(policy, "forward_single_step_onnx"):
            raise ValueError(f"{zip_path.name} is not an EntityAttentionRecurrentPolicy")
        policy.eval()

        # Pre-bake card encoder lookup table so card MLP runs zero times at inference.
        trunk = getattr(policy, "features_extractor", None)
        card_enc = getattr(trunk, "card_encoder", None)
        if card_enc is not None and hasattr(card_enc, "bake_for_export"):
            card_enc.bake_for_export()
        policy.to("cuda")

        self.obs_size = int(model.observation_space.shape[0])
        self.hidden_size = int(policy.lstm_actor.hidden_size)
        self.action_size = int(model.action_space.n)
        self.terminal_value = _check_terminal_value(model, requested_path)
        value_act = value_activation_mod.get(model)

        self.module = _CombinedStepModule(policy, value_act, self.amp_dtype).to("cuda").eval()
        self.buckets: List[_GraphBucket] = []
        self.max_batch = max(buckets)

        # Pinned host staging buffers sized to max_batch for fast DMA H2D / D2H.
        self.pin_obs = torch.empty((self.max_batch, self.obs_size), dtype=torch.float32, pin_memory=True)
        self.pin_h_in = torch.empty((self.max_batch, self.hidden_size), dtype=torch.float32, pin_memory=True)
        self.pin_c_in = torch.empty((self.max_batch, self.hidden_size), dtype=torch.float32, pin_memory=True)
        self.pin_logits = torch.empty((self.max_batch, self.action_size), dtype=torch.float32, pin_memory=True)
        self.pin_values = torch.empty((self.max_batch,), dtype=torch.float32, pin_memory=True)
        self.pin_h_out = torch.empty((self.max_batch, self.hidden_size), dtype=torch.float32, pin_memory=True)
        self.pin_c_out = torch.empty((self.max_batch, self.hidden_size), dtype=torch.float32, pin_memory=True)

        self.np_obs = self.pin_obs.numpy()
        self.np_h_in = self.pin_h_in.numpy()
        self.np_c_in = self.pin_c_in.numpy()
        self.np_logits = self.pin_logits.numpy()
        self.np_values = self.pin_values.numpy()
        self.np_h_out = self.pin_h_out.numpy()
        self.np_c_out = self.pin_c_out.numpy()

        t0 = time.perf_counter()
        self._capture_graphs(sorted(buckets))
        dt = time.perf_counter() - t0
        print(
            f"[gpu-eval] Loaded slot={slot_id} {zip_path.name} "
            f"(obs={self.obs_size} H={self.hidden_size} act={self.action_size} "
            f"terminal={self.terminal_value} dtype={dtype_name} buckets={list(sorted(buckets))}) "
            f"in {dt:.2f}s",
            flush=True,
        )

    @torch.inference_mode()
    def _capture_graphs(self, bucket_sizes: Sequence[int]) -> None:
        stream = torch.cuda.Stream()
        for b in bucket_sizes:
            obs_in = torch.zeros((b, self.obs_size), dtype=torch.float32, device="cuda")
            h_in = torch.zeros((1, b, self.hidden_size), dtype=torch.float32, device="cuda")
            c_in = torch.zeros((1, b, self.hidden_size), dtype=torch.float32, device="cuda")

            # Warmup on side stream before CUDA Graph capture (PyTorch requirement).
            with torch.cuda.stream(stream):
                for _ in range(3):
                    _ = self.module(obs_in, h_in, c_in)
            torch.cuda.current_stream().wait_stream(stream)
            torch.cuda.synchronize()

            g = torch.cuda.CUDAGraph()
            graph_kwargs = {"stream": stream}
            if self._graph_pool is not None:
                graph_kwargs["pool"] = self._graph_pool
            with torch.cuda.graph(g, **graph_kwargs):
                logits_out, values_out, h_out, c_out = self.module(obs_in, h_in, c_in)
            torch.cuda.synchronize()

            self.buckets.append(
                _GraphBucket(
                    batch_size=b,
                    graph=g,
                    obs_in=obs_in,
                    h_in=h_in,
                    c_in=c_in,
                    logits_out=logits_out,
                    values_out=values_out,
                    h_out=h_out,
                    c_out=c_out,
                )
            )

    def _select_bucket(self, batch: int) -> _GraphBucket:
        for b in self.buckets:
            if b.batch_size >= batch:
                return b
        return self.buckets[-1]

    @torch.inference_mode()
    def run_batch(self, requests: List["PendingEval"]) -> float:
        """Execute a coalesced list of PendingEval requests on GPU and populate responses."""
        total_b = sum(r.batch for r in requests)
        bucket = self._select_bucket(total_b)

        # Copy raw request payloads into pinned staging arrays.
        offset = 0
        obs_bytes_per_row = self.obs_size * 4
        h_bytes_per_row = self.hidden_size * 4
        for req in requests:
            b = req.batch
            obs_len = b * obs_bytes_per_row
            h_len = b * h_bytes_per_row
            mv = req.payload
            obs_arr = np.frombuffer(mv[:obs_len], dtype=np.float32).reshape(b, self.obs_size)
            h_arr = np.frombuffer(mv[obs_len : obs_len + h_len], dtype=np.float32).reshape(b, self.hidden_size)
            c_arr = np.frombuffer(
                mv[obs_len + h_len : obs_len + 2 * h_len], dtype=np.float32
            ).reshape(b, self.hidden_size)
            self.np_obs[offset : offset + b] = obs_arr
            self.np_h_in[offset : offset + b] = h_arr
            self.np_c_in[offset : offset + b] = c_arr
            offset += b

        t0 = time.perf_counter()
        # H2D DMA copy -> replay CUDA Graph -> D2H DMA copy.
        bucket.obs_in[:total_b].copy_(self.pin_obs[:total_b], non_blocking=True)
        bucket.h_in[0, :total_b].copy_(self.pin_h_in[:total_b], non_blocking=True)
        bucket.c_in[0, :total_b].copy_(self.pin_c_in[:total_b], non_blocking=True)

        bucket.graph.replay()

        self.pin_logits[:total_b].copy_(bucket.logits_out[:total_b], non_blocking=True)
        self.pin_values[:total_b].copy_(bucket.values_out[:total_b], non_blocking=True)
        self.pin_h_out[:total_b].copy_(bucket.h_out[:total_b], non_blocking=True)
        self.pin_c_out[:total_b].copy_(bucket.c_out[:total_b], non_blocking=True)
        torch.cuda.synchronize()
        gpu_ms = (time.perf_counter() - t0) * 1000.0

        # Slice per-request responses via single-copy bytearray and wake client threads.
        offset = 0
        act_b = self.action_size * 4
        h_b = self.hidden_size * 4
        for req in requests:
            b = req.batch
            l_len = b * act_b
            v_len = b * 4
            hc_len = b * h_b
            buf = bytearray(1 + l_len + v_len + 2 * hc_len)
            mv = memoryview(buf)
            pos = 1
            mv[pos : pos + l_len] = self.np_logits[offset : offset + b].view(np.uint8).reshape(-1)
            pos += l_len
            mv[pos : pos + v_len] = self.np_values[offset : offset + b].view(np.uint8).reshape(-1)
            pos += v_len
            mv[pos : pos + hc_len] = self.np_h_out[offset : offset + b].view(np.uint8).reshape(-1)
            pos += hc_len
            mv[pos : pos + hc_len] = self.np_c_out[offset : offset + b].view(np.uint8).reshape(-1)
            req.response = buf
            req.done.set()
            offset += b

        return gpu_ms


@dataclass
class PendingEval:
    slot_id: int
    batch: int
    payload: memoryview
    done: threading.Event = field(default_factory=threading.Event)
    response: Optional[bytes] = None
    error: Optional[str] = None


@dataclass
class PendingLoad:
    requested_path: str
    profile_obs_size: int
    done: threading.Event = field(default_factory=threading.Event)
    status: int = STATUS_ERROR
    slot_id: int = 0
    hidden_size: int = 0
    action_size: int = 0
    terminal_value: bool = False


class GpuBatchServer:
    def __init__(
        self,
        *,
        host: str,
        port: int,
        dtype: str,
        buckets: Sequence[int],
        target_batch: int,
        batch_wait_ms: float,
        model_dirs: Sequence[Path],
        preload: Sequence[str],
        stats_interval: float,
        max_slots: int = 8,
        min_free_vram_mb: int = 1536,
    ):
        self.host = host
        self.port = port
        self.dtype = dtype
        self.buckets = tuple(sorted(buckets))
        self.max_batch = max(self.buckets)
        self.target_batch = min(target_batch, self.max_batch)
        self.batch_wait_s = max(0.0, batch_wait_ms / 1000.0)
        self.model_dirs = [d.resolve() for d in model_dirs]
        self.preload = list(preload)
        self.stats_interval = stats_interval
        self.max_slots = max(0, int(max_slots))
        self.min_free_vram_mb = max(0, int(min_free_vram_mb))

        self._cond = threading.Condition()
        self._stop = False
        self._load_queue: collections.deque[PendingLoad] = collections.deque()
        self._eval_queues: Dict[int, collections.deque[PendingEval]] = {}
        self._slot_order: collections.deque[int] = collections.deque()
        self._queued_leaves: Dict[int, int] = {}
        self._slot_refcount: Dict[int, int] = {}
        self._slot_last_used: Dict[int, float] = {}
        self._next_slot_id = 0

        # Owned exclusively by the GPU worker thread:
        self._slots_by_id: Dict[int, CudaGraphSlot] = {}
        self._slot_by_zip: Dict[Path, CudaGraphSlot] = {}
        self._unsupported_paths: set[str] = set()
        self._capacity_logged_zips: set[Path] = set()
        self._graph_pool: Optional[Tuple[int, int]] = (
            torch.cuda.graph_pool_handle() if torch.cuda.is_available() else None
        )

        # Stats (updated on GPU thread)
        self._stat_batches = 0
        self._stat_leaves = 0
        self._stat_gpu_ms = 0.0
        self._stat_last_ts = time.perf_counter()

        self._gpu_ready = threading.Event()
        self._gpu_thread = threading.Thread(target=self._gpu_worker_loop, name="gpu-worker", daemon=True)

    def start(self) -> None:
        self._gpu_thread.start()
        self._gpu_ready.wait()

        srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        srv.bind((self.host, self.port))
        srv.listen(256)
        srv.settimeout(1.0)
        print(
            f"[gpu-eval] Listening on {self.host}:{self.port} "
            f"(dtype={self.dtype} target_batch={self.target_batch} "
            f"max_batch={self.max_batch} wait={self.batch_wait_s * 1000:.2f}ms)",
            flush=True,
        )

        try:
            while not self._stop:
                try:
                    conn, _addr = srv.accept()
                except socket.timeout:
                    continue
                conn.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                t = threading.Thread(target=self._handle_client, args=(conn,), daemon=True)
                t.start()
        finally:
            srv.close()
            self.stop()

    def stop(self) -> None:
        with self._cond:
            self._stop = True
            self._cond.notify_all()

    def _load_or_get_slot(self, requested_path: str, profile_obs_size: int) -> Tuple[int, Optional[CudaGraphSlot]]:
        if requested_path in self._unsupported_paths:
            return STATUS_UNSUPPORTED, None
        zip_path = _resolve_zip_path(requested_path, self.model_dirs)
        if zip_path is None:
            self._unsupported_paths.add(requested_path)
            print(
                f"[gpu-eval] No companion .zip for {Path(requested_path).name}; "
                f"returning STATUS_UNSUPPORTED (client falls back to CPU ONNX)",
                flush=True,
            )
            return STATUS_UNSUPPORTED, None

        existing = self._slot_by_zip.get(zip_path)
        if existing is not None:
            if profile_obs_size > 0 and existing.obs_size != profile_obs_size:
                print(
                    f"[gpu-eval] Profile obs mismatch for {zip_path.name}: "
                    f"model={existing.obs_size} vs client={profile_obs_size}",
                    flush=True,
                )
                return STATUS_UNSUPPORTED, None
            self._slot_last_used[existing.slot_id] = time.perf_counter()
            return STATUS_OK, existing

        self._maybe_evict_lru_slots()

        # Hard slot cap: never overflow GPU memory when all resident slots have active clients.
        if self.max_slots > 0 and len(self._slots_by_id) >= self.max_slots:
            if zip_path not in self._capacity_logged_zips:
                self._capacity_logged_zips.add(zip_path)
                print(
                    f"[gpu-eval] Resident slot cap reached ({len(self._slots_by_id)}/{self.max_slots}); "
                    f"returning STATUS_UNSUPPORTED for {zip_path.name} (client falls back to CPU ONNX)",
                    flush=True,
                )
            return STATUS_UNSUPPORTED, None

        # Dedicated VRAM headroom guard (prevents silent Windows WDDM shared-RAM thrashing).
        if self.min_free_vram_mb > 0 and len(self._slots_by_id) >= 1 and torch.cuda.is_available():
            try:
                free_bytes, _total_bytes = torch.cuda.mem_get_info()
                free_mb = free_bytes / (1024 * 1024)
                if free_mb < self.min_free_vram_mb:
                    if zip_path not in self._capacity_logged_zips:
                        self._capacity_logged_zips.add(zip_path)
                        print(
                            f"[gpu-eval] Free VRAM {free_mb:.0f} MiB < {self.min_free_vram_mb} MiB guard "
                            f"({len(self._slots_by_id)} slots loaded); returning STATUS_UNSUPPORTED for {zip_path.name}",
                            flush=True,
                        )
                    return STATUS_UNSUPPORTED, None
            except Exception:
                pass

        try:
            slot_id = self._next_slot_id
            self._next_slot_id += 1
            slot = CudaGraphSlot(
                slot_id=slot_id,
                zip_path=zip_path,
                requested_path=requested_path,
                dtype_name=self.dtype,
                buckets=self.buckets,
                graph_pool=self._graph_pool,
            )
            if profile_obs_size > 0 and slot.obs_size != profile_obs_size:
                print(
                    f"[gpu-eval] Profile obs mismatch for {zip_path.name}: "
                    f"model={slot.obs_size} vs client={profile_obs_size}",
                    flush=True,
                )
                return STATUS_UNSUPPORTED, None
            self._slots_by_id[slot_id] = slot
            self._slot_by_zip[zip_path] = slot
            self._eval_queues[slot_id] = collections.deque()
            self._queued_leaves[slot_id] = 0
            self._slot_refcount.setdefault(slot_id, 0)
            self._slot_last_used[slot_id] = time.perf_counter()
            return STATUS_OK, slot
        except Exception as exc:
            self._unsupported_paths.add(requested_path)
            print(
                f"[gpu-eval] Cannot load {zip_path.name} on GPU ({exc}); "
                f"returning STATUS_UNSUPPORTED",
                flush=True,
            )
            return STATUS_UNSUPPORTED, None

    def _maybe_evict_lru_slots(self) -> None:
        if self.max_slots <= 0 or len(self._slots_by_id) < self.max_slots:
            return
        with self._cond:
            evictable = [
                (self._slot_last_used.get(sid, 0.0), sid)
                for sid in list(self._slots_by_id.keys())
                if self._slot_refcount.get(sid, 0) <= 0 and self._queued_leaves.get(sid, 0) == 0
            ]
        evictable.sort()
        evicted_any = False
        for _ts, sid in evictable:
            if len(self._slots_by_id) < self.max_slots:
                break
            slot = self._slots_by_id.pop(sid, None)
            if slot is not None:
                self._slot_by_zip.pop(slot.zip_path, None)
                self._eval_queues.pop(sid, None)
                self._queued_leaves.pop(sid, None)
                self._slot_last_used.pop(sid, None)
                print(f"[gpu-eval] Evicted idle LRU slot={sid} ({slot.zip_path.name})", flush=True)
                del slot
                evicted_any = True
        if evicted_any and torch.cuda.is_available():
            torch.cuda.empty_cache()

    def _gpu_worker_loop(self) -> None:
        torch.backends.cuda.matmul.allow_tf32 = True
        torch.backends.cudnn.allow_tf32 = True
        for p in self.preload:
            self._load_or_get_slot(p, 0)
        self._gpu_ready.set()

        while True:
            # 1. Drain any pending model-load handshakes first.
            load_req: Optional[PendingLoad] = None
            batch_slot_id: Optional[int] = None
            batch_reqs: List[PendingEval] = []

            with self._cond:
                while not self._stop and not self._load_queue and not self._slot_order:
                    self._cond.wait(timeout=0.5)
                    self._maybe_log_stats()

                if self._stop:
                    return

                if self._load_queue:
                    load_req = self._load_queue.popleft()
                elif self._slot_order:
                    slot_id = self._slot_order[0]
                    # Adaptive micro-batching: wait briefly if below target_batch.
                    # On Windows, Condition.wait(sub-ms) rounds up to the 15.625ms OS tick,
                    # so sub-2ms coalescing releases the lock and yields cleanly instead.
                    if self.batch_wait_s > 0.0 and self._queued_leaves.get(slot_id, 0) < self.target_batch:
                        deadline = time.perf_counter() + self.batch_wait_s
                        if self.batch_wait_s <= 0.0025:
                            self._cond.release()
                            try:
                                while (
                                    not self._stop
                                    and not self._load_queue
                                    and self._queued_leaves.get(slot_id, 0) < self.target_batch
                                    and time.perf_counter() < deadline
                                ):
                                    time.sleep(0)
                            finally:
                                self._cond.acquire()
                        else:
                            while (
                                not self._stop
                                and not self._load_queue
                                and self._queued_leaves.get(slot_id, 0) < self.target_batch
                            ):
                                rem = deadline - time.perf_counter()
                                if rem <= 0.0:
                                    break
                                self._cond.wait(timeout=rem)

                    if self._load_queue:
                        load_req = self._load_queue.popleft()
                    else:
                        slot_id = self._slot_order.popleft()
                        q = self._eval_queues[slot_id]
                        acc = 0
                        while q:
                            nxt = q[0]
                            if acc > 0 and acc + nxt.batch > self.max_batch:
                                break
                            q.popleft()
                            batch_reqs.append(nxt)
                            acc += nxt.batch
                            self._queued_leaves[slot_id] -= nxt.batch
                            if acc >= self.max_batch:
                                break
                        if q:
                            # Re-append slot to back for round-robin fairness.
                            self._slot_order.append(slot_id)
                        batch_slot_id = slot_id

            if load_req is not None:
                status, slot = self._load_or_get_slot(load_req.requested_path, load_req.profile_obs_size)
                load_req.status = status
                if slot is not None:
                    load_req.slot_id = slot.slot_id
                    load_req.hidden_size = slot.hidden_size
                    load_req.action_size = slot.action_size
                    load_req.terminal_value = slot.terminal_value
                load_req.done.set()
                continue

            if batch_reqs and batch_slot_id is not None:
                slot = self._slots_by_id[batch_slot_id]
                try:
                    gpu_ms = slot.run_batch(batch_reqs)
                    leaves = sum(r.batch for r in batch_reqs)
                    self._stat_batches += 1
                    self._stat_leaves += leaves
                    self._stat_gpu_ms += gpu_ms
                except Exception as exc:
                    err_msg = f"{type(exc).__name__}: {exc}"
                    print(f"[gpu-eval] ERROR during run_batch: {err_msg}", flush=True)
                    for r in batch_reqs:
                        r.error = err_msg
                        r.done.set()
                self._maybe_log_stats()

    def _maybe_log_stats(self) -> None:
        if self.stats_interval <= 0:
            return
        now = time.perf_counter()
        dt = now - self._stat_last_ts
        if dt < self.stats_interval:
            return
        if self._stat_batches > 0:
            avg_bs = self._stat_leaves / self._stat_batches
            avg_ms = self._stat_gpu_ms / self._stat_batches
            lps = self._stat_leaves / dt
            est_gph = (lps * 3600.0) / 24240.0
            print(
                f"[gpu-eval] batches={self._stat_batches} leaves={self._stat_leaves} "
                f"avg_bs={avg_bs:.1f} gpu_ms={avg_ms:.2f} "
                f"throughput={lps:.0f} leaves/s (~{est_gph:.0f} 960/6 g/hr) "
                f"models={len(self._slots_by_id)}",
                flush=True,
            )
            self._stat_batches = 0
            self._stat_leaves = 0
            self._stat_gpu_ms = 0.0
        self._stat_last_ts = now

    def _handle_client(self, conn: socket.socket) -> None:
        bound_obs_size = 0
        bound_h_size = 0
        bound_slot_id: Optional[int] = None
        try:
            while True:
                op_mv = _recv_exact(conn, 1)
                if op_mv is None:
                    return
                op = op_mv[0]
                if op == OP_HANDSHAKE:
                    hdr = _recv_exact(conn, 8)
                    if hdr is None:
                        return
                    profile_obs_size, path_len = struct.unpack("<II", hdr)
                    path_mv = _recv_exact(conn, path_len)
                    if path_mv is None:
                        return
                    req_path = bytes(path_mv).decode("utf-8", errors="replace")

                    load_req = PendingLoad(requested_path=req_path, profile_obs_size=profile_obs_size)
                    with self._cond:
                        self._load_queue.append(load_req)
                        self._cond.notify()
                    load_req.done.wait()

                    resp = struct.pack(
                        "<BIIIB",
                        load_req.status,
                        load_req.slot_id,
                        load_req.hidden_size,
                        load_req.action_size,
                        1 if load_req.terminal_value else 0,
                    )
                    conn.sendall(resp)
                    if load_req.status == STATUS_OK:
                        bound_obs_size = profile_obs_size
                        bound_h_size = load_req.hidden_size
                        with self._cond:
                            if bound_slot_id is not None:
                                self._slot_refcount[bound_slot_id] = max(0, self._slot_refcount.get(bound_slot_id, 1) - 1)
                            bound_slot_id = load_req.slot_id
                            self._slot_refcount[bound_slot_id] = self._slot_refcount.get(bound_slot_id, 0) + 1
                    else:
                        return
                elif op == OP_EVAL:
                    hdr = _recv_exact(conn, 8)
                    if hdr is None:
                        return
                    slot_id, batch = struct.unpack("<II", hdr)
                    payload_bytes = batch * (bound_obs_size + 2 * bound_h_size) * 4
                    payload_mv = _recv_exact(conn, payload_bytes)
                    if payload_mv is None:
                        return

                    if batch > self.max_batch:
                        # Rare large request: reject cleanly instead of overflowing staging buffer.
                        conn.sendall(bytes([STATUS_ERROR]))
                        return

                    ev = PendingEval(slot_id=slot_id, batch=batch, payload=payload_mv)
                    with self._cond:
                        q = self._eval_queues.get(slot_id)
                        if q is None:
                            conn.sendall(bytes([STATUS_ERROR]))
                            return
                        was_empty = len(q) == 0
                        q.append(ev)
                        self._queued_leaves[slot_id] = self._queued_leaves.get(slot_id, 0) + batch
                        if was_empty:
                            self._slot_order.append(slot_id)
                        if self._queued_leaves[slot_id] >= self.target_batch or was_empty:
                            self._cond.notify()

                    ev.done.wait()
                    if ev.error is not None or ev.response is None:
                        conn.sendall(bytes([STATUS_ERROR]))
                        return
                    conn.sendall(ev.response)
                else:
                    return
        except (ConnectionResetError, BrokenPipeError, EOFError, OSError):
            return
        finally:
            if bound_slot_id is not None:
                with self._cond:
                    self._slot_refcount[bound_slot_id] = max(0, self._slot_refcount.get(bound_slot_id, 1) - 1)
                    self._slot_last_used[bound_slot_id] = time.perf_counter()
            try:
                conn.close()
            except OSError:
                pass


def main() -> None:
    parser = argparse.ArgumentParser(description="Shared CUDA-Graph GPU batching eval server for Rust MCTS.")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=19740)
    parser.add_argument("--dtype", choices=("fp16", "fp32", "bf16"), default="fp16")
    parser.add_argument(
        "--buckets",
        type=str,
        default=",".join(str(b) for b in DEFAULT_BUCKETS),
        help="Comma-separated CUDA Graph batch-size buckets (default: 6,12,18,24,36,48,64,96,128,192,256)",
    )
    parser.add_argument("--target-batch", type=int, default=64, help="Flush immediately once >= this many leaves are queued")
    parser.add_argument("--batch-wait-ms", type=float, default=0.35, help="Max coalescing wait in ms when below target-batch")
    parser.add_argument("--model-dirs", nargs="*", default=[], help="Extra directories to search for companion .zip checkpoints")
    parser.add_argument("--preload", nargs="*", default=[], help="Optional model paths to preload & capture CUDA Graphs before accepting clients")
    parser.add_argument("--stats-interval", type=float, default=10.0, help="Stats print interval in seconds (0=disable)")
    parser.add_argument("--max-slots", type=int, default=8, help="Max simultaneously resident CUDA-Graph model slots (LRU evicts idle slots; 0=unlimited)")
    parser.add_argument("--min-free-vram-mb", type=int, default=1536, help="Minimum free dedicated VRAM (MiB) required before loading an additional GPU slot (0=disable)")
    args = parser.parse_args()

    if not torch.cuda.is_available():
        raise SystemExit("ERROR: torch.cuda.is_available() is False; GPU eval server requires CUDA.")

    buckets = [int(x.strip()) for x in args.buckets.split(",") if x.strip()]
    server = GpuBatchServer(
        host=args.host,
        port=args.port,
        dtype=args.dtype,
        buckets=buckets,
        target_batch=args.target_batch,
        batch_wait_ms=args.batch_wait_ms,
        model_dirs=[Path(d) for d in args.model_dirs],
        preload=args.preload,
        stats_interval=args.stats_interval,
        max_slots=args.max_slots,
        min_free_vram_mb=args.min_free_vram_mb,
    )

    def _sig(_signum, _frame):
        server.stop()

    signal.signal(signal.SIGINT, _sig)
    signal.signal(signal.SIGTERM, _sig)
    winmm_active = False
    if sys.platform == "win32":
        try:
            ctypes.windll.winmm.timeBeginPeriod(1)
            winmm_active = True
        except Exception:
            pass
    try:
        server.start()
    finally:
        if winmm_active:
            try:
                ctypes.windll.winmm.timeEndPeriod(1)
            except Exception:
                pass


if __name__ == "__main__":
    main()
