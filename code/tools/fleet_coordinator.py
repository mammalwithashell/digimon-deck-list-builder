"""Dynamic work-stealing multi-host fleet coordinator for Digimon RL training & evaluation.

Coordinates any combination of local (RTX 4070 GPU server), Hetzner CPU (`ccx53`/`ccx63`),
and RunPod high-vCPU GPU pods via a shared work queue with automatic fault tolerance,
per-host throughput telemetry, parallel checkpoint broadcast, and portable Linux binary caching.
"""

from __future__ import annotations

import concurrent.futures
import queue
import subprocess
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable, Dict, Generic, List, Optional, Sequence, Tuple, TypeVar

from tools.fleet_hosts import (
    REPO_ROOT,
    FleetHost,
    bootstrap_linux_host,
    create_repo_source_tarball,
)

TItem = TypeVar("TItem")
TResult = TypeVar("TResult")


@dataclass
class HostTelemetry:
    host_id: str
    kind: str
    workers: int
    cost_per_hr: float
    completed_items: int = 0
    completed_units: int = 0  # e.g., games completed
    busy_seconds: float = 0.0
    failures: int = 0
    quarantined: bool = False

    @property
    def units_per_hr(self) -> float:
        return (self.completed_units / max(1e-3, self.busy_seconds)) * 3600.0 if self.completed_units > 0 else 0.0

    def to_dict(self) -> Dict[str, Any]:
        return {
            "host_id": self.host_id,
            "kind": self.kind,
            "workers": self.workers,
            "cost_per_hr": round(self.cost_per_hr, 4),
            "completed_items": self.completed_items,
            "completed_units": self.completed_units,
            "busy_seconds": round(self.busy_seconds, 2),
            "units_per_hr": round(self.units_per_hr, 1),
            "failures": self.failures,
            "quarantined": self.quarantined,
        }


@dataclass
class FleetRunReport:
    total_items: int
    total_units: int
    elapsed_seconds: float
    hosts: Dict[str, HostTelemetry] = field(default_factory=dict)

    @property
    def fleet_units_per_hr(self) -> float:
        return (self.total_units / max(1e-3, self.elapsed_seconds)) * 3600.0

    @property
    def estimated_cloud_cost_usd(self) -> float:
        hrs = self.elapsed_seconds / 3600.0
        return sum(h.cost_per_hr * hrs for h in self.hosts.values())

    def to_dict(self) -> Dict[str, Any]:
        return {
            "total_items": self.total_items,
            "total_units": self.total_units,
            "elapsed_seconds": round(self.elapsed_seconds, 2),
            "fleet_units_per_hr": round(self.fleet_units_per_hr, 1),
            "estimated_cloud_cost_usd": round(self.estimated_cloud_cost_usd, 3),
            "hosts": {k: v.to_dict() for k, v in self.hosts.items()},
        }


def _current_git_sha() -> str:
    try:
        res = subprocess.run(
            ["git", "rev-parse", "--short", "HEAD"],
            cwd=str(REPO_ROOT),
            capture_output=True,
            text=True,
            check=True,
        )
        return res.stdout.strip() or "unknown"
    except Exception:
        return "unknown"


def bootstrap_fleet_hosts(
    hosts: Sequence[FleetHost],
    *,
    cache_dir: Path = Path(r"E:\digimon-runs\fleet_cache"),
    prebuilt_linux_cli: Optional[Path] = None,
    prebuilt_linux_wheel: Optional[Path] = None,
) -> Optional[Path]:
    """Bootstrap all remote Linux hosts in `hosts`, compiling `digimon-engine-cli` at most once.

    Prefers building on Ubuntu 24.04 RunPod when present so the resulting binary & wheel
    run seamlessly on both RunPod and Hetzner.
    """
    remote_hosts = [h for h in hosts if not h.is_local]
    if not remote_hosts:
        return None

    cache_dir.mkdir(parents=True, exist_ok=True)
    sha = _current_git_sha()
    sha_cache = cache_dir / sha
    sha_cache.mkdir(parents=True, exist_ok=True)
    cached_bin = prebuilt_linux_cli or (sha_cache / "digimon-engine-cli")
    cached_whls = sorted(sha_cache.glob("digimon_engine-*.whl"))
    use_bin: Optional[Path] = cached_bin if cached_bin.is_file() else None
    use_whl: Optional[Path] = (
        prebuilt_linux_wheel
        if (prebuilt_linux_wheel is not None and prebuilt_linux_wheel.is_file())
        else (cached_whls[-1] if cached_whls else None)
    )

    repo_tar = sha_cache / "repo_src.tar.gz"
    create_repo_source_tarball(repo_tar)
    print(f"[fleet] Packed minimal repo tarball ({repo_tar.stat().st_size / 1e6:.1f} MB)", flush=True)

    need_whl = any(h.use_gpu_server for h in remote_hosts)
    remaining = list(remote_hosts)

    if use_bin is None or (need_whl and use_whl is None):
        # Prefer RunPod (Ubuntu 22.04, glibc 2.35 + Python 3.11) as the single build host if present.
        build_host = next((h for h in remaining if h.kind == "runpod"), remaining[0])
        remaining = [h for h in remaining if h is not build_host]
        built_bin, built_whl = bootstrap_linux_host(
            build_host,
            repo_tar=repo_tar,
            prebuilt_cli_bin=use_bin,
            prebuilt_py_wheel=use_whl,
            build_cli_here=(use_bin is None),
            build_py_wheel_here=(need_whl and use_whl is None and build_host.use_gpu_server),
        )
        import shutil

        if built_bin is not None and built_bin.is_file() and use_bin is None:
            shutil.copy2(built_bin, cached_bin)
            use_bin = cached_bin
        if built_whl is not None and built_whl.is_file() and use_whl is None:
            cached_whl = sha_cache / built_whl.name
            if built_whl.resolve() != cached_whl.resolve():
                shutil.copy2(built_whl, cached_whl)
            use_whl = cached_whl

    if remaining:
        with concurrent.futures.ThreadPoolExecutor(max_workers=len(remaining)) as ex:
            futs = {
                ex.submit(
                    bootstrap_linux_host,
                    h,
                    repo_tar=repo_tar,
                    prebuilt_cli_bin=use_bin,
                    prebuilt_py_wheel=use_whl if h.use_gpu_server else None,
                    build_py_wheel_here=(h.use_gpu_server and use_whl is None),
                ): h
                for h in remaining
            }
            for fut in concurrent.futures.as_completed(futs):
                h = futs[fut]
                fut.result()
                print(f"[{h.id}] Bootstrapped cleanly with cached Linux artifacts.", flush=True)

    return use_bin


def sync_files_to_fleet(
    hosts: Sequence[FleetHost],
    local_files: Sequence[Path],
    remote_rel_subdir: str,
) -> None:
    """Broadcast `local_files` to `<host.work_dir>/<remote_rel_subdir>` on all remote hosts in parallel."""
    remote_hosts = [h for h in hosts if not h.is_local]
    if not remote_hosts or not local_files:
        return
    with concurrent.futures.ThreadPoolExecutor(max_workers=len(remote_hosts)) as ex:
        futs = {
            ex.submit(h.upload_files, local_files, f"{h.work_dir}/{remote_rel_subdir.strip('/')}"): h
            for h in remote_hosts
        }
        for fut in concurrent.futures.as_completed(futs):
            fut.result()


def run_work_queue(
    hosts: Sequence[FleetHost],
    work_items: Sequence[TItem],
    execute_fn: Callable[[FleetHost, Sequence[TItem]], Sequence[TResult]],
    *,
    on_result: Optional[Callable[[FleetHost, TItem, TResult], None]] = None,
    item_units_fn: Callable[[TItem], int] = lambda _x: 1,
    host_batch_size_fn: Optional[Callable[[FleetHost], int]] = None,
    min_batch_items: int = 1,
    max_host_failures: int = 2,
    max_item_retries: int = 3,
    log_interval_s: float = 20.0,
    unit_label: str = "games",
) -> FleetRunReport:
    """Execute `work_items` across `hosts` via dynamic work-stealing with per-host adaptive batching.

    Each host pulls up to `host_batch_size_fn(host)` items (default `1`) from the shared queue,
    executes them in one call via `execute_fn(host, batch_items) -> batch_results`, and
    automatically shrinks tail batches near queue exhaustion so fast/slow hosts finish together.
    """
    if not hosts:
        raise ValueError("run_work_queue requires at least one FleetHost")
    if not work_items:
        return FleetRunReport(
            total_items=0,
            total_units=0,
            elapsed_seconds=0.0,
            hosts={h.id: HostTelemetry(h.id, h.kind, h.workers, h.cost_per_hr) for h in hosts},
        )

    total_items = len(work_items)
    total_units = sum(item_units_fn(it) for it in work_items)
    t_start = time.perf_counter()

    # Shared queue of (item_index, item, attempt_count)
    pending: List[Tuple[int, TItem, int]] = [(idx, it, 0) for idx, it in enumerate(work_items)]
    cond = threading.Condition()
    telem: Dict[str, HostTelemetry] = {
        h.id: HostTelemetry(h.id, h.kind, h.workers, h.cost_per_hr) for h in hosts
    }
    consec_fail: Dict[str, int] = {h.id: 0 for h in hosts}
    active_hosts = len(hosts)
    done_items = 0
    done_units = 0
    last_log_ts = t_start
    fatal_error: List[Exception] = []

    def _log_progress(force: bool = False) -> None:
        nonlocal last_log_ts
        now = time.perf_counter()
        if not force and (now - last_log_ts) < log_interval_s:
            return
        last_log_ts = now
        el = max(1e-3, now - t_start)
        fleet_rate = (done_units / el) * 3600.0
        rem_units = max(0, total_units - done_units)
        eta_m = (rem_units / max(1.0, fleet_rate)) * 60.0 if done_units > 0 else 0.0
        per_host = " | ".join(
            f"{t.host_id}:{t.completed_units}({t.units_per_hr:.0f}/h{'!' if t.quarantined else ''})"
            for t in telem.values()
        )
        print(
            f"[fleet] {done_items}/{total_items} slices ({done_units}/{total_units} {unit_label}) "
            f"in {el:.1f}s | {fleet_rate:.0f} {unit_label}/hr | ETA {eta_m:.1f}m | {per_host}",
            flush=True,
        )

    def _worker(host: FleetHost) -> None:
        nonlocal active_hosts, done_items, done_units
        max_bs = max(1, int(host_batch_size_fn(host))) if host_batch_size_fn else 1
        try:
            while True:
                batch_entries: List[Tuple[int, TItem, int]] = []
                with cond:
                    while not pending and done_items < total_items and not fatal_error:
                        cond.wait(timeout=0.5)
                    if fatal_error or (not pending and done_items >= total_items):
                        return
                    # Shrink tail batch cleanly so all active hosts share the final items,
                    # bounded below by `min_batch_items` to avoid tiny startup-dominated tail trips.
                    fair_cap = max(max(1, int(min_batch_items)), (len(pending) + max(1, active_hosts) - 1) // max(1, active_hosts))
                    take = min(max_bs, fair_cap, len(pending))
                    batch_entries = pending[:take]
                    del pending[:take]

                batch_items = [e[1] for e in batch_entries]
                batch_units = sum(item_units_fn(it) for it in batch_items)
                t0 = time.perf_counter()
                try:
                    results = list(execute_fn(host, batch_items))
                    if len(results) != len(batch_items):
                        raise RuntimeError(
                            f"execute_fn returned {len(results)} results for {len(batch_items)} items"
                        )
                except Exception as exc:
                    dt = time.perf_counter() - t0
                    with cond:
                        telem[host.id].failures += 1
                        consec_fail[host.id] += 1
                        print(
                            f"[fleet] [{host.id}] batch of {len(batch_items)} failed ({dt:.1f}s): {exc}",
                            flush=True,
                        )
                        for idx, it, att in batch_entries:
                            if att + 1 < max_item_retries:
                                pending.append((idx, it, att + 1))
                            else:
                                fatal_error.append(
                                    RuntimeError(
                                        f"Item #{idx} exceeded max_item_retries ({max_item_retries}): {exc}"
                                    )
                                )
                        if consec_fail[host.id] >= max_host_failures:
                            telem[host.id].quarantined = True
                            active_hosts -= 1
                            print(
                                f"[fleet] [{host.id}] QUARANTINED after {consec_fail[host.id]} consecutive failures "
                                f"({active_hosts} host(s) remaining).",
                                flush=True,
                            )
                            if active_hosts <= 0 and not fatal_error:
                                fatal_error.append(
                                    RuntimeError(f"All fleet hosts quarantined; last error on {host.id}: {exc}")
                                )
                            cond.notify_all()
                            return
                        cond.notify_all()
                    continue

                dt = time.perf_counter() - t0
                with cond:
                    consec_fail[host.id] = 0
                    telem[host.id].completed_items += len(batch_items)
                    telem[host.id].completed_units += batch_units
                    telem[host.id].busy_seconds += dt
                    if on_result is not None:
                        for it, res in zip(batch_items, results):
                            on_result(host, it, res)
                    done_items += len(batch_items)
                    done_units += batch_units
                    if done_items >= total_items:
                        _log_progress(force=True)
                        cond.notify_all()
                        return
                    _log_progress(force=False)
        except Exception as exc:
            with cond:
                fatal_error.append(exc)
                cond.notify_all()

    threads = [threading.Thread(target=_worker, args=(h,), name=f"fleet-{h.id}", daemon=True) for h in hosts]
    for t in threads:
        t.start()
    for t in threads:
        t.join()

    if fatal_error:
        raise fatal_error[0]

    return FleetRunReport(
        total_items=total_items,
        total_units=total_units,
        elapsed_seconds=time.perf_counter() - t_start,
        hosts=telem,
    )
