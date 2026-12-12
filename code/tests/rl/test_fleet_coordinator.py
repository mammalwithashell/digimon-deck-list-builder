"""Unit tests for the multi-host fleet coordinator, cloud teardown guard, and matchup matrix tool."""
from __future__ import annotations

import json
import threading
import time
from pathlib import Path
from typing import List, Sequence

import pytest

from tools.fleet_coordinator import run_work_queue
from tools.fleet_hosts import FleetGuard, FleetHost
from tools.run_matchup_matrix import (
    PairSlice,
    SliceResult,
    build_matrix_outputs,
    load_completed_jsonl,
    plan_missing_slices,
    wilson_ci_95,
)


def _dummy_host(hid: str, workers: int = 8, kind: str = "ssh", cost: float = 0.5) -> FleetHost:
    return FleetHost(
        id=hid,
        kind=kind,
        workers=workers,
        cli_bin="/bin/true",
        cards_json="/tmp/cards.json",
        work_dir="/tmp/work",
        repo_dir="/tmp/repo",
        cost_per_hr=cost,
    )


def test_dynamic_work_stealing_and_host_quarantine_requeue() -> None:
    fast = _dummy_host("fast-hz", workers=4, kind="hetzner", cost=1.2)
    flaky = _dummy_host("flaky-rp", workers=2, kind="runpod", cost=0.5)
    local = _dummy_host("local-4070", workers=2, kind="local", cost=0.0)

    items = list(range(20))
    seen: List[int] = []
    lock = threading.Lock()

    def execute_fn(host: FleetHost, batch: Sequence[int]) -> List[int]:
        if host.id == "flaky-rp":
            raise RuntimeError("simulated community cloud disconnect")
        time.sleep(0.01 if host.id == "fast-hz" else 0.025)
        return [x * 10 for x in batch]

    def on_result(_host: FleetHost, item: int, res: int) -> None:
        assert res == item * 10
        with lock:
            seen.append(item)

    report = run_work_queue(
        [fast, flaky, local],
        items,
        execute_fn,
        on_result=on_result,
        item_units_fn=lambda _x: 4,
        host_batch_size_fn=lambda h: h.workers,
        max_host_failures=2,
        max_item_retries=4,
        log_interval_s=999.0,
    )

    assert sorted(seen) == items
    assert report.total_items == 20
    assert report.total_units == 80
    assert report.hosts["flaky-rp"].quarantined is True
    assert report.hosts["flaky-rp"].failures == 2
    assert report.hosts["fast-hz"].completed_items + report.hosts["local-4070"].completed_items == 20


def test_fleet_guard_tears_down_cloud_hosts_even_on_exception() -> None:
    deleted_hz: List[str] = []
    terminated_rp: List[str] = []

    class FakeHz:
        def delete_server(self, name: str) -> None:
            deleted_hz.append(name)

        def list_servers(self):
            return []

    class FakeRp:
        def terminate_pod(self, pod_id: str) -> None:
            terminated_rp.append(pod_id)

        def list_pods(self):
            return []

    with pytest.raises(ValueError, match="boom"):
        with FleetGuard(runpod_client=FakeRp(), hetzner_client=FakeHz()) as guard:  # type: ignore[arg-type]
            guard.track_hetzner("digimon-test-hz1")
            guard.track_runpod("pod-abc123")
            raise ValueError("boom")

    assert deleted_hz == ["digimon-test-hz1"]
    assert terminated_rp == ["pod-abc123"]


def test_plan_missing_slices_resume_top_up_and_report_outputs(tmp_path: Path) -> None:
    archs = ["Alpha", "Beta", "Gamma", "Delta"]
    # Initial 4g/pair plan (6 pairs x 1 slice = 6 slices)
    s4 = plan_missing_slices(archs, games_per_pair=4, games_per_slice=4, base_seed=1000, completed_keys=set())
    assert len(s4) == 6
    assert all(s.slice_idx == 0 and s.games == 4 for s in s4)

    # Simulate completing those 6 slices into pairs.jsonl
    jsonl_path = tmp_path / "pairs.jsonl"
    done_rows = [
        SliceResult(
            pair_idx=s.pair_idx,
            arch_a=s.arch_a,
            arch_b=s.arch_b,
            slice_idx=s.slice_idx,
            games=4,
            seed=s.seed,
            wins_a=3,
            wins_b=1,
            draws=0,
            truncated=0,
            host_id="local-4070",
        )
        for s in s4
    ]
    jsonl_path.write_text("\n".join(json.dumps(r.__dict__) for r in done_rows) + "\n", encoding="utf-8")

    # Resume and top up to 12g/pair -> only 12 new slices (slice_idx 1 & 2) with non-overlapping seeds!
    loaded = load_completed_jsonl(jsonl_path)
    assert len(loaded) == 6
    completed_keys = {(r.arch_a, r.arch_b, r.slice_idx) for r in loaded}
    s12 = plan_missing_slices(archs, games_per_pair=12, games_per_slice=4, base_seed=1000, completed_keys=completed_keys)
    assert len(s12) == 12
    assert {s.slice_idx for s in s12} == {1, 2}
    assert set(s.seed for s in s4).isdisjoint(set(s.seed for s in s12))

    # Build matrix.json + heatmap.png + report.md cleanly
    j_path, p_path, m_path = build_matrix_outputs(
        archs=archs,
        results=loaded,
        out_dir=tmp_path / "out",
        model_label="v3.5_test",
        sims=160,
        worlds=4,
        reduced_sims=32,
        games_per_pair=4,
    )
    assert j_path.is_file() and p_path.is_file() and m_path.is_file()
    data = json.loads(j_path.read_text(encoding="utf-8"))
    assert data["total_games"] == 24
    assert data["ranking"][0]["archetype"] == "Alpha"
    lo, hi = wilson_ci_95(9, 12)
    assert 0.45 < lo < 0.75 < hi < 0.96
